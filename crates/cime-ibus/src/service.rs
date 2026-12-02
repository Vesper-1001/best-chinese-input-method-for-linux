//! D-Bus objects: the IBus factory and one engine object per input context.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use cime_core::{
    Candidate, DEFAULT_PAGE_SIZE, Dictionary, DoublePinyinScheme, Engine, Selection, UserModel,
};
use log::warn;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, Value};
use zbus::{ObjectServer, fdo, interface};

use crate::protocol::{
    ACCEL_MASK, ENGINE_NAME, KEY_BACKSPACE, KEY_DOWN, KEY_END, KEY_ESCAPE, KEY_HOME, KEY_KP_ENTER,
    KEY_LEFT, KEY_PAGE_DOWN, KEY_PAGE_UP, KEY_RETURN, KEY_RIGHT, KEY_SPACE, KEY_UP, MOD_RELEASE,
    PREEDIT_CLEAR, chinese_punctuation, ibus_lookup_table, ibus_text,
};

/// State shared by every engine object in this process.
pub struct Shared {
    pub dict: Arc<Dictionary>,
    pub user: Arc<Mutex<UserModel>>,
    pub next_engine_id: AtomicU32,
}

pub struct Factory {
    shared: Arc<Shared>,
}

impl Factory {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

#[interface(name = "org.freedesktop.IBus.Factory")]
impl Factory {
    async fn create_engine(
        &mut self,
        name: String,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<ObjectPath<'static>> {
        if name != ENGINE_NAME && !name.starts_with("cime:") {
            return Err(fdo::Error::Failed(format!("unknown engine: {name}")));
        }

        let id = self.shared.next_engine_id.fetch_add(1, Ordering::Relaxed);
        let path = format!("/org/freedesktop/IBus/Engine/{id}");
        let object_path = ObjectPath::try_from(path)
            .map_err(|e| fdo::Error::Failed(format!("bad engine path: {e}")))?;

        let engine = CimeEngine::new(Arc::clone(&self.shared.dict), Arc::clone(&self.shared.user));

        server
            .at(object_path.clone(), engine)
            .await
            .map_err(|e| fdo::Error::Failed(format!("register engine: {e}")))?;

        Ok(object_path)
    }
}

/// One input context.
pub struct CimeEngine {
    core: Engine,
}

impl CimeEngine {
    fn new(dict: Arc<Dictionary>, user: Arc<Mutex<UserModel>>) -> Self {
        let mut core = Engine::new(dict, user);
        core.set_page_size(DEFAULT_PAGE_SIZE);
        if let Ok(value) = std::env::var("CIME_DOUBLE_PINYIN") {
            match DoublePinyinScheme::from_name(&value) {
                Some(scheme) => core.set_double_pinyin(Some(scheme)),
                None => warn!("unknown CIME_DOUBLE_PINYIN scheme: {value}"),
            }
        }
        if std::env::var("CIME_FUZZY").is_ok_and(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        }) {
            core.set_fuzzy(true);
        }
        Self { core }
    }

    /// The current page of candidates and the cursor inside it.
    fn page(&self) -> (&[Candidate], usize) {
        let start = self.core.page_start();
        let end = (start + self.core.page_size()).min(self.core.candidates().len());
        let cursor = self.core.selected().saturating_sub(start);
        (&self.core.candidates()[start..end], cursor)
    }

    async fn refresh(&self, se: &SignalEmitter<'_>) {
        let buffer = self.core.buffer().to_owned();
        let visible = !buffer.is_empty();
        let cursor = buffer.chars().count() as u32;

        if let Err(error) =
            Self::update_preedit_text(se, ibus_text(buffer), cursor, visible, PREEDIT_CLEAR).await
        {
            warn!("UpdatePreeditText failed: {error}");
        }

        let (candidates, cursor_in_page) = self.page();
        let texts: Vec<String> = candidates.iter().map(|c| c.text.clone()).collect();
        let table_visible = !texts.is_empty();

        let table = ibus_lookup_table(
            &texts,
            self.core.page_size() as u32,
            cursor_in_page as u32,
            table_visible,
        );
        if let Err(error) = Self::update_lookup_table(se, table, table_visible).await {
            warn!("UpdateLookupTable failed: {error}");
        }
    }

    async fn commit(&self, se: &SignalEmitter<'_>, selection: Selection) {
        if let Err(error) = Self::commit_text(se, ibus_text(selection.text)).await {
            warn!("CommitText failed: {error}");
        }
        // A selection may leave a trailing, not-yet-complete syllable behind.
        self.refresh(se).await;
    }

    fn commit_current_or_raw(&mut self) -> Option<Selection> {
        let mut selection = self.core.commit_selected();
        if selection.is_none() {
            selection = self.core.commit_raw();
        }
        selection
    }
}

#[interface(name = "org.freedesktop.IBus.Engine")]
impl CimeEngine {
    async fn process_key_event(
        &mut self,
        #[zbus(signal_emitter)] se: SignalEmitter<'_>,
        keyval: u32,
        _keycode: u32,
        state: u32,
    ) -> fdo::Result<bool> {
        if state & MOD_RELEASE != 0 {
            return Ok(false);
        }
        if state & ACCEL_MASK != 0 {
            return Ok(false);
        }

        // Microsoft double Pinyin uses `;` as the `ing` final key.
        if keyval == 0x3b
            && self.core.double_pinyin_scheme() == Some(DoublePinyinScheme::Mspy)
            && !self.core.buffer().is_empty()
        {
            if self.core.push_char(';') {
                self.refresh(&se).await;
                return Ok(true);
            }
            return Ok(false);
        }

        // `lu:` is the ASCII spelling of `lü`; only rewrite the colon while
        // the buffer is actually in that state.
        if keyval == 0x3a && self.core.buffer().ends_with('u') {
            self.core.push_char(':');
            self.refresh(&se).await;
            return Ok(true);
        }

        match keyval {
            KEY_BACKSPACE => {
                if self.core.backspace() {
                    self.refresh(&se).await;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            KEY_RETURN | KEY_KP_ENTER | KEY_SPACE => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                if let Some(selection) = self.commit_current_or_raw() {
                    self.commit(&se, selection).await;
                }
                Ok(true)
            }
            KEY_ESCAPE => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                self.core.clear();
                self.refresh(&se).await;
                Ok(true)
            }
            KEY_LEFT | KEY_UP => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                self.core.move_selection(-1);
                self.refresh(&se).await;
                Ok(true)
            }
            KEY_RIGHT | KEY_DOWN => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                self.core.move_selection(1);
                self.refresh(&se).await;
                Ok(true)
            }
            KEY_PAGE_UP => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                self.core.move_page(-1);
                self.refresh(&se).await;
                Ok(true)
            }
            KEY_PAGE_DOWN => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                self.core.move_page(1);
                self.refresh(&se).await;
                Ok(true)
            }
            KEY_HOME => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                while self.core.move_selection(-1) {}
                self.refresh(&se).await;
                Ok(true)
            }
            KEY_END => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                while self.core.move_selection(1) {}
                self.refresh(&se).await;
                Ok(true)
            }
            key @ 0x31..=0x39 => {
                if !self.core.is_composing() {
                    return Ok(false);
                }
                let index = (key - 0x31) as usize;
                if let Some(selection) = self.core.select_in_page(index) {
                    self.commit(&se, selection).await;
                }
                Ok(true)
            }
            key if (0x41..=0x5a).contains(&key) || (0x61..=0x7a).contains(&key) => {
                let c = char::from_u32(key).unwrap_or('a');
                if !self.core.push_char(c) {
                    return Ok(false);
                }
                self.refresh(&se).await;
                Ok(true)
            }
            key if (0x80..=0x10ffff).contains(&key) => {
                if let Some(c) = char::from_u32(key)
                    && self.core.push_char(c)
                {
                    self.refresh(&se).await;
                    return Ok(true);
                }
                Ok(false)
            }
            key => {
                let Some(punctuation) = chinese_punctuation(key) else {
                    return Ok(false);
                };

                if self.core.is_composing() {
                    // Only commit punctuation with a candidate that consumes
                    // the whole buffer; otherwise swallow the key so we never
                    // leak a half-typed syllable into the application.
                    let full = self
                        .core
                        .candidates()
                        .get(self.core.selected())
                        .is_some_and(|c| c.consumed == self.core.buffer().len());
                    if !full {
                        return Ok(true);
                    }
                    if let Some(selection) = self.core.commit_selected() {
                        self.commit(&se, selection).await;
                    }
                }

                if let Err(error) = Self::commit_text(&se, ibus_text(punctuation.to_owned())).await
                {
                    warn!("commit punctuation failed: {error}");
                }
                Ok(true)
            }
        }
    }

    async fn focus_in(&mut self, #[zbus(signal_emitter)] se: SignalEmitter<'_>) -> fdo::Result<()> {
        self.refresh(&se).await;
        Ok(())
    }

    fn focus_in_id(&mut self, _object_path: String, _client: String) -> fdo::Result<()> {
        Ok(())
    }

    async fn focus_out(
        &mut self,
        #[zbus(signal_emitter)] se: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.core.clear();
        if let Err(error) = self.core.flush_user() {
            warn!("flush user model: {error}");
        }
        self.refresh(&se).await;
        Ok(())
    }

    fn focus_out_id(&mut self, _object_path: String) -> fdo::Result<()> {
        Ok(())
    }

    async fn reset(&mut self, #[zbus(signal_emitter)] se: SignalEmitter<'_>) -> fdo::Result<()> {
        self.core.clear();
        if let Err(error) = self.core.flush_user() {
            warn!("flush user model: {error}");
        }
        self.refresh(&se).await;
        Ok(())
    }

    async fn enable(&mut self, #[zbus(signal_emitter)] se: SignalEmitter<'_>) -> fdo::Result<()> {
        self.refresh(&se).await;
        Ok(())
    }

    async fn disable(&mut self, #[zbus(signal_emitter)] se: SignalEmitter<'_>) -> fdo::Result<()> {
        self.core.clear();
        if let Err(error) = self.core.flush_user() {
            warn!("flush user model: {error}");
        }
        self.refresh(&se).await;
        Ok(())
    }

    async fn candidate_clicked(
        &mut self,
        #[zbus(signal_emitter)] se: SignalEmitter<'_>,
        index: u32,
        _button: u32,
        _state: u32,
    ) -> fdo::Result<()> {
        if let Some(selection) = self.core.select_in_page(index as usize) {
            self.commit(&se, selection).await;
        }
        Ok(())
    }

    async fn page_up(&mut self, #[zbus(signal_emitter)] se: SignalEmitter<'_>) -> fdo::Result<()> {
        self.core.move_page(-1);
        self.refresh(&se).await;
        Ok(())
    }

    async fn page_down(
        &mut self,
        #[zbus(signal_emitter)] se: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.core.move_page(1);
        self.refresh(&se).await;
        Ok(())
    }

    async fn cursor_up(
        &mut self,
        #[zbus(signal_emitter)] se: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.core.move_selection(-1);
        self.refresh(&se).await;
        Ok(())
    }

    async fn cursor_down(
        &mut self,
        #[zbus(signal_emitter)] se: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.core.move_selection(1);
        self.refresh(&se).await;
        Ok(())
    }

    fn set_cursor_location(&mut self, _x: i32, _y: i32, _w: i32, _h: i32) -> fdo::Result<()> {
        Ok(())
    }

    fn set_capabilities(&mut self, _caps: u32) -> fdo::Result<()> {
        Ok(())
    }

    fn property_activate(&mut self, _name: String, _state: u32) -> fdo::Result<()> {
        Ok(())
    }

    fn property_show(&mut self, _name: String) -> fdo::Result<()> {
        Ok(())
    }

    fn property_hide(&mut self, _name: String) -> fdo::Result<()> {
        Ok(())
    }

    fn set_surrounding_text(
        &mut self,
        _text: Value<'_>,
        _cursor_pos: u32,
        _anchor_pos: u32,
    ) -> fdo::Result<()> {
        Ok(())
    }

    fn process_hand_writing_event(&mut self, _coordinates: Vec<f64>) -> fdo::Result<()> {
        Ok(())
    }

    fn cancel_hand_writing(&mut self, _n_strokes: u32) -> fdo::Result<()> {
        Ok(())
    }

    #[zbus(signal)]
    async fn commit_text(se: &SignalEmitter<'_>, text: Value<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_preedit_text(
        se: &SignalEmitter<'_>,
        text: Value<'_>,
        cursor_pos: u32,
        visible: bool,
        mode: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_lookup_table(
        se: &SignalEmitter<'_>,
        table: Value<'_>,
        visible: bool,
    ) -> zbus::Result<()>;
}
