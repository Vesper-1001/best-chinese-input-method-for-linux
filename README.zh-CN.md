# CIME — 面向 Linux 的现代中文输入法

[English](README.md) | **简体中文**

> Linux 上「最好的中文输入法」还不存在。CIME 是一个认真去做的尝试：
> 一个快速、隐私、可改造的拼音引擎，原生跑在 GNOME / IBus 上，
> 没有 C 依赖，也不需要为了打字去折腾输入法框架。

**状态：早期 MVP（v0.1）。** 整条链路已经能跑通，但输入质量还打不过
RIME 和 IBus 智能拼音，后续路线见 [docs/roadmap.md](docs/roadmap.md)。

## 为什么还要做一个输入法？

Linux 上不缺能用的中文输入法，缺的是**容易改、启动快、默认隐私**的那一个。
CIME 的出发点：

- **纯 Rust IBus 引擎。** 直接用 `zbus` 讲 D-Bus 协议，
  不需要 `libibus`、GObject 或 C++ 框架。
- **一个小核心，多个前端。** 同一个引擎同时驱动 CLI 和 IBus，
  以后接 Fcitx5、原生 Wayland 也不用重写核心。
- **默认本地。** 没有云、没有遥测、没有账号。用户词频就是
  `~/.local/share/cime/user.tsv` 一个文本文件。
- **可改造。** 50 万词条的 TSV 词库、能读懂的 beam search 排序器、
  Apache-2.0 代码。
- **GNOME 原生。** IBus 本来就是 Ubuntu / GNOME 的默认框架，CIME 注册为
  IBus 组件，不需要 GTK/Qt 输入模块环境变量；部分系统安装后需要注销一次。

## 现在能做什么

- 拼音 → 中文，内置 **约 50 万词条**（词、短语、pinyin-data 中可用的汉字读音）。
- **整句组合**：beam search 在词库上找最优切分，
  `woaini` → 我爱你，`nihaoma` → 你好吗。
- **可选模糊音**：z/zh、c/ch、s/sh、n/l、an/ang、en/eng、in/ing，
  精确匹配优先；CLI 用 `--fuzzy`，IBus 环境设置 `CIME_FUZZY=1`。
- **表驱动双拼**：自然码、小鹤、微软、ABC；CLI 用
  `--double-pinyin flypy`，IBus 环境设置 `CIME_DOUBLE_PINYIN=flypy`。
  保留原始编码的 consumed 和解码后的音节边界。
- **用户词频学习**：选过的候选会提升，并持久化到本地。
- **预构建词库索引**：50 万词条的 trie 可序列化成紧凑二进制；
  开发机上冷启动从解析 TSV 的约 1.7 秒降到约 0.16 秒。
  `cime --build-index` 可手动生成，安装器会自动构建并使用，
  TSV 始终作为回退。
- **IBus 引擎**：支持 GNOME/Wayland 和 X11，带预编辑、候选框、
  翻页、数字选择、中文标点。
- **CLI 前端**：调参、脚本、排查排序问题。
- Linux / Windows 测试，以及可独立运行的 IBus 协议冒烟测试脚本
  （`tools/*-smoke-test.sh`）。

还没做：音节级模糊音、五笔、二元/三元语言模型、Fcitx5、
候选框主题、发行版打包。

## 安装（Linux）

要求：Rust 1.89+、IBus、GNOME/IBus 桌面。

```bash
git clone https://github.com/Vesper-1001/best-chinese-input-method-for-linux.git
cd best-chinese-input-method-for-linux

# 可选：从固定版本的开放数据重新生成词库
# python3 tools/build_dict.py

# 推荐：系统级安装（有系统 IBus 缓存时更可靠）
cargo build --release --locked -p cime-ibus
sudo bash scripts/install.sh --system --no-build

# 或者当前用户安装（不需要 sudo）：
# bash scripts/install.sh
```

然后打开 **设置 → 键盘 → 输入源 → + → 汉语 → CIME 拼音**，
用 `Super+Space` 切换。

安装脚本会检测系统 IBus 缓存；如果用户级组件可能被忽略，它会提示改用
`--system`。用户级安装可能需要注销一次，让 daemon 读到新的组件路径。
安装器还会在词库旁构建 `dict.idx`；如果构建失败，引擎会回退到解析 TSV。

模糊音默认关闭。IBus 引擎需要在 IBus 的 systemd drop-in 里加
`Environment="CIME_FUZZY=1"`（或导出到 daemon 环境）并重启 IBus；
CLI 用 `--fuzzy`。

双拼同样默认关闭：IBus 设置 `CIME_DOUBLE_PINYIN=flypy`（或 `ziranma`、
`mspy`、`abc`），CLI 用 `cime --double-pinyin flypy nihc`。

卸载：系统级用 `sudo bash scripts/uninstall.sh --system`；
用户级用 `bash scripts/uninstall.sh --purge`（加 `--purge` 连词库和词频一起删）。

## 不装 IBus 也能试

```bash
cargo run -p cime-cli -- --dict data/seed.tsv nihao
cargo run -p cime-cli -- --dict data/seed.tsv --interactive
cargo run -p cime-cli -- --dict data/seed.tsv --double-pinyin flypy nihc
cargo run -p cime-cli -- --dict data/dict.tsv --build-index data/dict.idx
cargo run -p cime-cli -- --dict data/dict.idx nihao
```

CLI 也适合用来检查排序改动：

```text
buffer: nihao
page 1/20:
> 1. 你好           score   -4.66 consumed 5
  2. 你号           score   -5.39 consumed 5
  ...
```

## 架构

```text
                +-------------------+
                |    cime-core      |
  按键 ───────► | 缓冲区 → 排序器   | ───────► 候选
                | 词库 + 用户模型   |
                +---------+---------+
                          │
          +---------------+---------------+
          │                               │
   cime-cli（调试）                cime-ibus（Linux）
                                   zbus → org.freedesktop.IBus
```

- `crates/cime-core`：无第三方依赖的拼音核心。字节 trie 找出每个位置
  开始的所有词库匹配，再用 k-best beam search 选整句。细节见
  [docs/architecture.md](docs/architecture.md)。
- `crates/cime-cli`：终端前端。
- `crates/cime-ibus`：纯 Rust IBus 引擎，直接实现
  `org.freedesktop.IBus.Factory` 和 `org.freedesktop.IBus.Engine`，
  自己序列化 `IBusText` / `IBusLookupTable`。
- `data/dict.tsv`：由固定版本的开放数据生成；因为包含 CC-CEDICT 数据，
  合并后的词库以 **CC BY-SA 4.0** 分发（[来源](data/SOURCES.md)、
  [署名](data/NOTICE.md)）。
- `tools/build_dict.py`：固定 commit + SHA-256 校验的可复现词库流水线。
- `scripts/install.sh`：用户级/系统级安装、组件注册、IBus 缓存处理、
  systemd / environment.d 持久化。

## 路线图

1. **v0.2 — 输入质量**：词库调优、模糊音、双拼、标点、候选词频校准。
2. **v0.3 — 语言模型**：二元/三元排序、上下文相关切分。
3. **v0.4 — 覆盖更多桌面**：Fcitx5 插件、原生 Wayland
   `input-method-v2`。
4. **v0.5 — 智能化**：可选的端侧模型重排、个人短语提取、多机同步。
5. **v1.0 — 产品化**：deb/rpm/AUR/Flatpak、设置界面、主题、基准测试。

细节和「最好」的衡量标准见 [docs/roadmap.md](docs/roadmap.md)。

## 参与贡献

欢迎贡献。先读 [CONTRIBUTING.md](CONTRIBUTING.md)，或者直接开 issue：
一句话、一张截图、一段排序很差的语料都可以。排序问题尤其有价值。

## 许可

源代码：[Apache-2.0](LICENSE)。生成的词库数据：
[CC BY-SA 4.0](data/LICENSE-CC-BY-SA-4.0)（包含 CC-CEDICT 数据）。
来源与署名见 [data/SOURCES.md](data/SOURCES.md) 和
[data/NOTICE.md](data/NOTICE.md)。
