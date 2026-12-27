<div align="center">

<img src="assets/readme/banner.zh-CN.webp" alt="MTC Calculator：Multicrew Tank Combat 火炮计算器" width="100%">

<p>
  <a href="https://mtc-calc.dev/zh/"><img alt="官网：mtc-calc.dev" src="https://img.shields.io/badge/website-mtc--calc.dev-E4AE47?style=flat-square&labelColor=181E22"></a>
  <a href="https://github.com/Akureyri-i/mtc-calc/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/Akureyri-i/mtc-calc?style=flat-square&label=release&color=E4AE47&labelColor=181E22"></a>
  <a href="https://github.com/Akureyri-i/mtc-calc/releases"><img alt="下载量" src="https://img.shields.io/github/downloads/Akureyri-i/mtc-calc/total?style=flat-square&color=E4AE47&labelColor=181E22"></a>
  <img alt="Windows 10 和 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-E4AE47?style=flat-square&labelColor=181E22">
  <a href="LICENSE"><img alt="MIT 许可证" src="https://img.shields.io/badge/license-MIT-E4AE47?style=flat-square&labelColor=181E22"></a>
</p>

<a href="README.md">English</a> · <b>简体中文</b>

</div>

<br>

MTC Calculator 是 [Multicrew Tank Combat](https://www.roblox.com/games/95721658376580/Multicrew-Tank-Combat) 的火炮计算器，运行时显示在 Roblox 画面上方。在大地图上放置标记后，计算器算出每个目标的仰角、方位和装药，显示在游戏自身的读数旁边。

> [!NOTE]
> 计算器只读取屏幕上显示的画面，不读取游戏内存，不向 Roblox 注入任何内容，也不向游戏发送任何键盘或鼠标输入。瞄准、装填和开火均由玩家自己操作。

<p align="center">
  <img src="assets/readme/plan.webp" alt="在大地图上放置标记，计划面板中每个目标都出现射击方案" width="100%">
  <br>
  <sub>实际对局的回放：在大地图上每放置一个标记，计划面板中即增加该目标的装药、飞行时间和弹道。</sub>
</p>

<table>
  <tr>
    <td width="50%" align="center"><img src="assets/readme/aim-off.webp" alt="指示条位于游戏读数旁，显示还需调整的仰角和方位"></td>
    <td width="50%" align="center"><img src="assets/readme/aim-on.webp" alt="对准后指示条的两个圆点均变为绿色"></td>
  </tr>
  <tr>
    <td valign="top"><sub>在炮手位时，左侧的指示条显示在右侧的游戏读数旁边，标出目标角度以及仰角、方位还需调整多少。</sub></td>
    <td valign="top"><sub>进入容差范围后两个圆点变为绿色，表示可以开火。</sub></td>
  </tr>
</table>

## 功能

<table>
  <tr>
    <td width="40%" valign="top">
      <img src="assets/readme/plan-panel.zh-CN.webp" alt="计划面板：已装高装药在 186 m 处被地面挡住并放大 8 倍显示，自动改荐低装药越过坡面">
    </td>
    <td width="60%" valign="top">
      <h3>计划面板</h3>
      <p>打开大地图时，计划面板显示在地图旁边，列出每个标记和据点的距离、推荐装药和飞行时间。选择一个目标后，还会显示高差、方位、标记精度、高低两条弹道以及沿射击方向的 1:1 地形剖面、放大窗与地图专属景物（树木、房屋、碉堡、树篱和水面，可在“剖面景物”中开关）。</p>
      <p>低弹道被地形或不可破坏障碍挡住时，面板在火炮仰角范围内自动改用高弹道或其他装药；可破坏的树和围栏标注“可能受阻”，时间引信超出路程上限时给出空炸提示。弹道上方的“自动 | 手动”可切换：单击另一种弹道即对该目标固定使用，单击“自动”恢复。</p>
      <br>
      <h3>炮手面板与指示条</h3>
      <img src="assets/readme/gunner-hud.webp" alt="炮手面板和指示条位于游戏角度读数旁">
      <p>坐在炮手位时，炮手面板和指示条显示在游戏的仰角、方位读数旁边，标出目标角度和还需调整的量。</p>
    </td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <img src="assets/readme/flight.zh-CN.webp" alt="小地图下方的飞行卡片：一组火箭已全部落地，另一组正在飞行">
    </td>
    <td width="60%" valign="top">
      <h3>飞行卡片</h3>
      <p>未打开大地图时，每次开炮后小地图下方出现一张卡片：左侧是弹道和地形剖面，炮弹沿弹道飞行并显示距落地的秒数；右侧是正北朝上的俯视图，标出射击方向、红色的致死半径、琥珀色的杀伤半径和每发的落点 X。</p>
      <p>同一门炮用同一弹种和装药射向同一处的几发共用一张卡片，火箭炮的每一枚都会记录；全部落地后显示落地发数和偏离预测落点的距离。俯视图的底图可在设置的“飞行卡片俯视图”中选择地形、地图或关闭，整个面板可在“炮弹飞行面板”中隐藏。</p>
    </td>
  </tr>
  <tr>
    <td colspan="2">
      <h3>状态卡片与检查清单</h3>
      <img src="assets/readme/status.zh-CN.webp" alt="状态卡片说明游戏界面不是英文，检查清单列出每一项检查" width="100%">
      <p>游戏界面不是英文、Roblox 以管理员身份运行、炮手位未找到角度读数、地图数据下载失败或无法识别地图时，屏幕上显示状态卡片，写明原因和处理方法；从卡片打开检查清单，可查看捕获、游戏、座位与火炮、地图、射击各项的状态。</p>
    </td>
  </tr>
  <tr>
    <td colspan="2">
      <h3>装填提示</h3>
      <img src="assets/readme/loading.webp" alt="装填菜单中每档装药旁的红绿圆点" width="100%">
      <p>打开装填菜单时，每种弹的每档装药旁有一个圆点：绿色表示可以到达选中的目标，红色表示超出射程。面板上同时显示推荐使用的装药。</p>
    </td>
  </tr>
</table>

**其他功能**

- 自动识别当前地图和自己的炮位，打开一次大地图即可完成设置。
- 在地图上显示预测落点，并识别每发炮弹的实际落点；火箭炮读取弹药格下方的剩余数，每发射一枚记录一发。
- 子母弹在大地图和俯视图上标出九成与五成落区，计划面板显示“九成落区”（沿射向长 × 横向宽）；自动优先选用能正常抛撒的弹道和装药，全都不抛撒时标明“不抛撒”。落点取全部子弹药 X 的中心。
- 标点扩展至 A–K，大地图放大时钉在 5 m 游戏格点上，右键删标和清空当场生效；内嵌字体在各显示缩放下读取标点编号。
- M270 可识别弹种和按 R 切换的装药；只有一种弹种的火炮，识别出火炮后即确定弹种；按卡片和弹药栏图标区分 VT 与 PF 弹。
- 弹种、装药或火炮识别有误或未识别时，可单击面板上的“弹种”“装药”一行手动选择；选择保存在对应的弹药栏格子上，选择“自动”恢复识别结果。
- 小队中有多名成员放置标记时，计划面板顶部显示各字母的标记数，单击即可切换跟随的标记；在大地图上单击任意成员的标记也可直接选择。
- 支持私人服的调试地图：在设置中启用“私人服调试地图”。
- 按窗口大小和 Windows 显示缩放自动适配，已在 100% 至 225% 下测试，详见下方常见问题。
- 界面提供中文和英文，在设置窗口右上角切换；未设置时跟随 Windows 显示语言。
- 随程序附带弹药数据，之后每天自动更新；地图数据（地形、障碍和地图图片）在首次用到时分块续传下载。
- 资源占用：实测对局中约 0.15 至 0.3 个 CPU 核心，内存 100 至 200 MB。

## 开始使用

1. 从 [Releases](https://github.com/Akureyri-i/mtc-calc/releases/latest) 下载 `MTC-Calculator.exe`，大小约 14 MB，放在任意位置即可运行，无需安装。
2. 打开 Roblox 进入 [Multicrew Tank Combat](https://www.roblox.com/games/95721658376580/Multicrew-Tank-Combat)，然后运行程序。
3. 坐上火炮的炮手位，按 M 打开一次大地图以识别地图和炮位，再装填一发炮弹以识别弹种和装药。屏幕上出现炮手面板和指示条即表示计算器已开始工作。
4. 在大地图上右键放置标记，计划面板和炮手面板中即出现该目标的射击方案。

计算器没有自己的窗口，运行时的图标位于屏幕右下角的通知区域；右键图标可生成问题报告、打开日志文件夹或退出。

**更新版本**：先在通知区域图标的右键菜单中退出旧版本，再运行新版本替换即可，设置会保留。

B 站有玩家制作的使用教程：[MTC 全新智能火炮计算器手把手使用教学](https://b23.tv/mUuyNY7)。

**系统要求**：64 位 Windows 10 1803 或更新的版本，或者 Windows 11；Roblox 桌面版。Windows 10 1803 和 1809（如 LTSC 2019），以及无法直接捕获窗口的电脑，每次打开 Roblox 后计算器会请求在 Windows 的捕获选择窗口中选择 Roblox 窗口。更早的 Windows 版本不支持。

**游戏设置**：请确认以下设置：

- 游戏设置的 GUNNER 一节：Align action bar 保持 Center。这一节的其他设置（弹药栏颜色、炮名横排或竖排、装填时是否展开弹药栏、瞄准时隐藏小地图）可按需设置，但弹药栏颜色不支持白、灰、黑。
- 关闭 Roblox 的自动翻译，游戏界面保持英文。
- 不要使用替换游戏字体的字体包。Roblox 设置中的“文本大小”保持默认或调大一格；调大两格及以上时游戏会截断自身文字，计算器无法读取。
- Roblox 以管理员身份运行时，计算器也需以管理员身份运行。

首次启动时，计算器会询问是否发送匿名统计数据。选择“发送”之前不会发送任何数据；之后可在设置的“诊断”一节随时更改。收集的内容增加时，已选择发送的玩家会再次被询问。

## 隐私

计算器在本机运行，只读取 Roblox 窗口的画面，不记录键盘输入的文字，日志只保存在本机。启用统计分享后，发送的是每发炮弹和每次运行的数值记录，不包含截图、玩家名或文件路径。问题报告在本机生成，由玩家自行决定是否发送。详见[隐私说明](PRIVACY.zh-CN.md)。

## 常见问题

<details>
<summary><b>这算外挂吗？</b></summary>
<br>
计算器做的事情与录屏软件相同：读取 Roblox 窗口的画面，并在其上方显示自己的窗口。它不读取、不修改、也不自动操作 Roblox 中的任何内容，每一发炮弹都由玩家自己瞄准、装填和开火。
</details>

<details>
<summary><b>支持哪些火炮？</b></summary>
<br>
支持游戏数据中标为火炮的武器，包括自行火炮、牵引火炮、迫击炮和火箭炮。发射点现结合仰角与所在座位偏移校准（涵盖 M109、M109A6、2S19、2S33、2S7、2A64M、D-30、Centurion AVRE、M270、TOS-1A、Rocketetet 与 60 mm 迫击炮等）。突击虎的 380 mm 火箭在数据中标为火炮，但尚未测试。坦克炮弹游戏不显示俯仰读数，例如 125 mm 炮的 3OF26，不在支持范围内。
</details>

<details>
<summary><b>屏幕不是 2560×1440 能用吗？</b></summary>
<br>
通常可以。计算器按窗口大小和 Windows 显示缩放自动适配：开发时主要在 2560×1440、150% 下使用，在 1920×1080、100% 下完成过完整对局，并在 2560×1440 上测试过 175%、200% 和 225%。其他屏幕尺寸和缩放没有逐一测试；遇到无法识别的情况，请按下文生成问题报告。
</details>

<details>
<summary><b>落点不准怎么办？</b></summary>
<br>
请先确认以下几点：

- 炮位是否为最新：移动过车辆后，在大地图上放大到能看清自己的箭头，再单击面板上的“更新炮位”。
- 面板是否提示“可能受阻”：弹道经过树时，炮弹可能中途被挡住；可换用更低的装药或高弹道。
- 开炮时指示条的两个圆点是否都为绿色。

确认以上几点后仍明显偏离的，请生成问题报告，并尽量附上落点的录屏。
</details>

<details>
<summary><b>宣传视频中的炮弹飞行过程在哪里打开？</b></summary>
<br>
无需打开：每次开炮后，在未打开大地图时，小地图下方的飞行面板会显示炮弹沿弹道飞越地形的过程和距落地的秒数。可在设置的“炮弹飞行面板”一行显示或隐藏。
</details>

<details>
<summary><b>下载很慢怎么办？</b></summary>
<br>
GitHub 在中国大陆访问可能较慢或不稳定，可以加入 QQ 反馈群 578437313，从群文件下载。
</details>

<details>
<summary><b>Windows 提示“已保护你的电脑”，是否安全？</b></summary>
<br>
未使用付费证书签名的程序都会出现这一提示，本程序没有签名。单击“更多信息”，再单击“仍要运行”即可。全部源代码在本仓库公开。0.1.7 之后的版本由 GitHub Actions 从本仓库编译，GitHub 为每次编译签发可供核对的构建证明；也可以按下文自行编译。
</details>

<details>
<summary><b>遇到问题如何反馈？</b></summary>
<br>
单击面板上的齿轮图标打开设置，在“问题报告”一行单击“生成报告”，然后用[问题报告表单](https://github.com/Akureyri-i/mtc-calc/issues/new?template=bug_report.yml)新建 Issue 并附上选中的 zip 文件，或直接发到 QQ 群。面板没有出现时，可右键通知区域中的计算器图标，选择“生成问题报告”；问题与画面显示有关时选择“生成问题报告（附截图）”。在设置里生成时，问题与画面显示有关请勾选“附截图”。附截图时，报告会附上计算器读取的几处画面，以及最近几次识别失败时的画面，座位菜单中的玩家名会被涂黑。
</details>

## 已知问题

- 炮还在转动时开火，落点可能偏离预测 100 m 以上。
- 可破坏的树和围栏只标注“可能受阻”，平射时若对局中尚未被打掉仍可能挡住炮弹。
- 高装药极低平角发射子母弹时，偶有一团子弹药落在预测九成落区之外。
- 拖动大地图时，目标标注会轻微抖动。
- Zone 11 放大后的大地图配准不够稳定，目标可能时有时无。
- 在某档装药的射程边缘，推荐装药可能来回切换。
- 1920×1080 下的 CPU 占用约为 2560×1440 的两倍，约 0.3 个核心。
- 下车后站在自己的空车图标上时，炮位可能不更新。

尚未支持：不依赖地图的手动模式。

## 界面翻译

界面文字保存在 `crates/mtc-overlay/lang/` 下的语言文件中：`en.json` 为英文，`zh-CN.json` 为中文。欢迎通过 Pull Request 提交其他语言的翻译或修改现有翻译；合并后会在下一个版本中发布，并在更新说明中致谢。游戏自身的词语保持英文，与游戏界面一致，包括装药、弹种和炮名、按键字母。

## 从源码构建

需要 Windows 和较新的稳定版 Rust（edition 2024）。

```powershell
cargo build --release
cargo test --release
```

这样编译出的程序会打开控制台窗口显示输出，便于开发。发布版由 `python -I tools/build/package.py` 编译，使用 `gui`、`bundle` 两个特性：不显示控制台，输出只写入日志文件；程序附带 `assets/fonts` 中的字体和 `data/bundle` 中的弹药数据。

需要游戏录像的测试在本机没有录像时会自动跳过。

### 核对下载的文件

0.1.7 之后的版本由[发布工作流](.github/workflows/release.yml)在 GitHub 的机器上按版本标签对应的提交编译，GitHub 为该文件签发构建证明（build provenance attestation）。安装 [GitHub CLI](https://cli.github.com/) 后运行：

```powershell
gh attestation verify MTC-Calculator.exe -R Akureyri-i/mtc-calc
```

输出会列出编译该文件的提交和工作流。

如需确认该文件只由本仓库的源码编译而成，可以自行编译。从 0.2.4 起，同一份源码在任何一天、任何一台 Windows 电脑上编译，得到的文件都逐字节相同：

1. 安装 [Python](https://www.python.org/downloads/) 3.11 或更高版本，以及 [Rust](https://rustup.rs)。不需要 Visual Studio，Rust 安装程序提示安装时可以跳过。
2. 下载该版本的源码，即[发布页面](https://github.com/Akureyri-i/mtc-calc/releases)中的 *Source code (zip)*。
3. 在源码文件夹中运行 `python -I tools/build/package.py`。脚本会下载编译所用的编译器和库，约 330 MB，来自微软和 rust-lang.org，版本和校验和写在脚本中，然后编译出 `dist\MTC-Calculator.exe`。
4. 将脚本显示的 SHA-256 与发布说明中的对照。

## 致谢

- grand-hawk 的 [artillery-calculator](https://github.com/grand-hawk/artillery-calculator)（MIT）：本项目最初的弹道模型和地图配置来自该项目，地图图片和高度数据也由其地图服务提供。
- [MTC wiki](https://multicrew.wiki) 的数据服务：武器和弹药数据。
- [Montserrat](https://github.com/JulietaUla/Montserrat) 字体（SIL Open Font License）：游戏界面使用的字体，计算器用它识别游戏文字，并绘制自己的界面。
- [Titillium Web](https://github.com/accademia/Titillium) 字体（SIL Open Font License）：游戏地图标点使用的字体，用于在各种显示缩放下识别标点文字。

Multicrew Tank Combat 和 Roblox 归各自的所有者所有。本项目为玩家自制工具，与 Roblox 公司及游戏开发方无关。

本项目以 [MIT 许可证](LICENSE) 发布。部分代码来自其他项目，按各自的许可证使用，见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
