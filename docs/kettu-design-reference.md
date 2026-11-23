# FastVibe 桌面布局与消息规范

## 当前基准

FastVibe 以 Kettu v0.1.9 的公开源码为对照，在 Rust 和 GPUI Kit 中实现同样的布局和交互。源码中的组件、样式和测试用于核实细节。下表记录已核对的逻辑尺寸。桌面默认以 110% 显示，AppKit 负责绘制原生窗口按钮。[Kettu v0.1.9 源码](https://github.com/KettuAI/Kettu/tree/78111d91a3efdb9e7321de8d9aab15141f89a2ca)

| 元素 | 逻辑规格 |
| --- | --- |
| 窗口 | 默认 1280 × 820，最小 960 × 600，尺寸为系统点 |
| 主面板 | 与窗框间距 8，圆角 12 |
| 侧栏 | 默认宽 272，可调整至 200–400；窄于或等于 900 时使用抽屉 |
| 会话行 | 标题右侧预留 16 的状态位。悬停 600ms 后在行右侧 10、上移 4 的位置打开宽 340 的预览卡。卡片展示最多 2 个现存产物和 3 个 PR 或 issue 引用；没有这些输出时，显示最近回复的三行摘要 |
| 侧栏缓存状态 | 空闲会话没有请求记录或缓存已过期时，14 的助手图标转灰，透明度为 40%。临近过期时，16 的状态位显示直径 8、描边 1.5 的警示环，优先于未读点。悬停预览底部同时显示会话状态与缓存剩余时间，估算值单独标明。 |
| 侧栏多选 | ⌘（Windows/Linux 为 Ctrl）逐个选择，Shift 按可见行连选，Esc 清除选择。选中行共用批量菜单，归档后可在 6 秒内撤销。[选择规则](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/stores/session-selection.ts) · [批量菜单](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/sidebar/session-menu-model.ts#L156-L200) |
| 已读状态 | 可见窗格会读掉对应会话的未读点。后台完成的会话使用 6 的未读点，折叠窗格与总览后的聊天保留未读状态。侧栏和总览共用这份状态 |
| 总览 | 默认 Flow 并按状态分组，视图和分组在重启后保留。状态计数按钮高 40，分组标题高 34，表格行高 52。Inbox 行高 46，宽度不超过 900 时详情放在列表下方。Timeline 展示最近 120 分钟，以半小时为刻度，每个会话显示最近一轮 |
| 分屏 | 最多 9 个窗格，最小 360 × 240，分隔带宽 8 |
| 会话标题栏 | 高 52，工具按钮 28，图标通常 16 |
| 执行清单 | 标题栏按钮高 24，分段环直径 14。窗格宽度超过 640 时显示当前步骤序号和总数，超过 768 时显示步骤名称。悬停 200ms 展开完整清单。方案正文留在消息里，可展开和复制 |
| 会话内容 | 小／默认／大三档的输入字号为 14／15／16，正文字号为 13／14／15。消息和输入框共用净宽上限 680／728／776，两侧留白 32 |
| 项目菜单 | 弹层宽 280，搜索栏高 36。最近项目列表最高 288，支持按名称或路径搜索及方向键选择。同名项目显示路径提示。「无项目」会话使用独立工作目录 |
| 新会话工作树 | 弹层宽 340，与触发按钮间距 8。选择本地或新工作树，按本地和远程分组搜索基础分支。从首页进入基础分支或分支名时，页面移动 28 并交叉淡化，弹层高度跟随内容过渡，时长 200ms。返回时焦点回到原来的入口。开启减少动态效果时即时切换。外部切换分支或更新引用时，已打开的菜单同步刷新，并按完整分支引用保留键盘高亮。已删除的基础分支会在菜单提示。选择工作树时可预设分支名，首条消息发送时创建并绑定独立工作目录。输入框下方预留高 20 的说明行 |
| 项目工作树设置 | 侧栏项目菜单打开宽 480 的设置面板，可编辑分支模板、复制路径、初始化命令与首条消息是否等待。准备进度、命令输出、重试及跳过位于会话输入框上方 |
| 已归档会话 | 设置和项目菜单打开同一归档列表，按归档时间倒序排列。每行显示 32 的会话图标位、项目和归档时间，可直接恢复或打开删除确认。旧记录仍可操作，时间仅在有归档记录时显示。[归档设置](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/settings/archived-section.tsx) |
| 设置窗口 | 居中浮层宽至多 1060，窗口两侧各保留至少 32，上下各留 56，圆角 16。会话、分屏和工作区页面留在遮罩下。打开时聚焦当前分区，关闭后回到原来的焦点。[设置窗口](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/settings/settings-page.tsx#L76-L122) · [窗口尺寸](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/styles/affect.css#L2490-L2513) |
| 设置搜索 | 桌面设置导航宽 236，搜索框高 32，图标 14。结果按设置分区显示并标注匹配项。⌘F／Ctrl+F 聚焦并选中查询，Esc 清除查询。点击结果后滚动到对应设置行，并高亮 1200 ms。[设置搜索](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/settings/settings-page.tsx) |
| 全局搜索 | 侧栏搜索或 ⌘K／Ctrl+K 打开宽 600 的浮层。搜索行高 48，范围按钮高 26，普通结果高 36，带对话摘录的结果高 52。空查询显示 6 个最近项和操作，全部范围按类型各显示前三项，可跳到对应范围查看其余结果。Tab 切换范围，上下键选中结果，Enter 打开。对话结果复用会话查找定位到原消息。[Kettu 搜索交互](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/search/search-dialog.tsx) |
| 对话索引 | 从可见的已完成消息生成 SQLite 三元组索引。启动后在后台准备，每次查询补齐变化的回合。同条消息需包含所有搜索词，短词按字面匹配。归档过滤和结果定位沿用实时会话状态。首次构建量大时在搜索面板显示进度。[Kettu 对话索引](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/search/index.ts) |
| 永久删除会话 | 确认框宽 420，单个会话显示标题，批量选择显示数量。工作树和未提交文件用 15 的 Git 图标和圆角 10 的提示卡表示。确认删除后逐个询问是否移除独占的工作树。保留目录会继续删除会话记录，共享目录会直接跳过。侧栏、会话顶栏和归档列表共用确认流程。[删除对话框](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/sidebar/session-menu.tsx#L990-L1200) |
| 会话菜单快捷键 | 菜单打开时，P 置顶，R 重命名，F 分叉，T 重试，A 归档，⌘.／Ctrl+. 停止。侧栏 U 切换已读状态，顶栏 Ctrl+反引号打开终端。分屏子菜单用 ⌘+反斜杠／Ctrl+反斜杠向右分屏，加 Shift 向下分屏。普通退格键进入删除确认框，⌘+退格／Ctrl+退格或按住修饰键点击删除时先检查本地文件和运行中的工作。工作树仍独立确认。[菜单按键](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/sidebar/session-menu-model.ts#L33-L55) · [快速删除](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/sidebar/session-menu.tsx#L1012-L1036) |
| 会话分叉 | 顶栏和侧栏为工作树会话提供新工作树和同工作树两项。F 和回复下的分叉按钮默认创建独立工作树。聊天记录截取到选中的已结束回复，会话菜单在源会话运行时取上一轮已结束回复。独立工作树从源会话记录的分支当前提交创建，按项目设置复制文件及初始化。新会话同名时增加编号。[菜单选项](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/sidebar/session-menu.tsx#L309-L334) · [工作树分叉](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/sessions.ts#L9523-L9541) |
| 侧栏会话移除 | 最多 6 条可见删除行使用粒子，按行错开 40 ms，从左到右扫描 320 ms，并加上最多 110 ms 的随机延迟。扫过后行高在 200 ms 内收起。归档和较大批量删除先淡出 150 ms，再用 180 ms 收起。撤销归档后行在 180 ms 内淡入；减少动态效果时保留淡变。[粒子时序](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/lib/dust.ts) · [行进出时序](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/sidebar/row-exit.ts) |
| 会话工作树标记 | 顶栏会话菜单之后、PR 徽标之前显示分支胶囊，高 24、图标 13，分支名最多宽 160。侧栏会话行显示高 20 的图标。悬停显示分支和路径，侧栏延迟 400 毫秒并替代普通会话预览。打开的工作树优先使用当前检出的分支，未打开时显示会话记录。目录丢失时提示下次发送会从记录的分支恢复。目录与分支均不存在时显示状态条，已排队消息仍可查看，会话菜单仍可更改目录。[工作树标记](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/worktree/worktree-tag.tsx) · [工作树状态](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/worktree/worktree-state.tsx) |
| 输入框附件 | 文件卡片高 40、最大宽 240、图标 16，卡片间距 8；图片预览最大 224 × 112 |
| 添加菜单 | 与输入框等宽，与当前窗格四边至少相距 8。上方可容纳 160 或完整菜单时优先向上展开，空间有限时列表内滚动。方向键、Home 和 End 选择操作，@ 引用项目文件，/ 打开可用命令。Esc 回到打开菜单的加号，全局快捷键打开时回到草稿。Tab 从加号继续移动焦点。[菜单定位与键盘行为](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/components/affect/chat-composer.tsx#L942-L1074) |
| 添加与权限菜单动效 | 菜单列表保持最终宽度，从按钮一侧展开 380ms，关闭用 260ms。文字延后 100ms 淡入，当前行的高亮在相邻选项间滑动。关闭时立即释放焦点与鼠标响应。系统开启减少动态效果时直接切换。[菜单过渡](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/components/affect/chat-composer.tsx#L1820-L1879) |
| 输入区 | 草稿从两行起随折行增高，最多占窗口高度的 40%，上限为 384 逻辑像素。输入卡片和底栏的 0.5 发丝线绘制在布局外。宽度不超过 400 时审批按钮保留 28 的图标按钮；模型名让出空间，当前思考强度仍然可见。[草稿高度](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/composer/editor.tsx#L65-L81) · [模型按钮](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/components/affect/model-picker.tsx#L840-L870) |
| 发送按钮 | 主输入框、排队、侧聊与引用回复共用直径 28 的按钮，箭头 16、描边 1.8。可发送时使用主题蓝的浅色底，空草稿显示灰色。运行中的停止按钮使用实色底和 8 × 8 方块 |
| 输入框队列 | 单击发送或使用当前发送快捷键入队。支持立即跟进时，长按发送 450ms 打开宽 312 的菜单。卡片高 58，底部藏入输入框 26，每层两侧各收进 12。悬停或聚焦后展开三行，行距 34。触控板每移动 44 滚过一行，松开 140ms 后对齐。方向键选择消息，Esc 回到输入框 |
| 权限模式 | 面板宽 392，宽度受当前窗格约束。每行用名称、说明、16 的图标和选中勾展示实际模式，完全访问单列在分隔线下。数字键直接选择，草稿内 Shift+Tab 循环普通模式。新会话继承普通模式，完全访问仅对明确选择的会话生效。[模式列表](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/composer/mode-control.tsx) · [循环规则](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/composer/modes.ts) |
| 模型菜单 | 主面板宽 380，模型行高 44，无评分时为 40。更多模型的搜索面板宽 260，结果行高 32。数字 1–4 选择主列表中的模型 |
| 思考强度 | 分段控件内边距 2，按钮高 24。编辑器中按 Alt+E 循环切换可用强度 |
| 输入历史 | 光标在首个视觉行时按 ↑ 回看，末行按 ↓ 前进，Esc 恢复草稿 |
| 草稿引用 | 文件和网址与已发送消息共用高 22 的标签。手输时可继续编辑，光标离开后显示标签。悬停 350 毫秒可预览，文件支持定位到引用行。粘贴单个网址后，6 秒内可点击「保留为文本」或按 ⌘⇧V（Windows/Linux 为 Ctrl+Shift+V） |
| 上下文窗口 | 浮层宽 320，与按钮右边缘对齐，从上方相隔 8 打开。浮层受当前窗格边缘约束，展开长列表时在内部滚动。容量图共 216 格。使用量字号 20、行高 28。支持分类报告的会话可展开工具、技能和记忆文件。分类行高 26，明细行高 22，列表最多占 9 行。可见的运行会话通过当前连接刷新数据，同一会话的窗格共享一次读取，浮层收起时底栏仍会更新。运行结束保留同一次请求的读数，打开历史会话的浮层时按需使用只读临时连接。未上报分类时显示已知的总量。[Kettu 用量浮层源码](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/composer/usage.tsx#L451-L557) |
| 上下文分类 | 容量图与面板顶部数字共用一份报告。消息、记忆文件、系统工具和 MCP 工具按固定顺序显示。自动压缩预留单列，未分类用量占用相应格数。悬停分类或用键盘聚焦可展开的行，会同步高亮格子并显示该分类比例。首次读取显示三行骨架，更新时保留已有明细。[Kettu 分类顺序](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/composer/context-bar.ts) |
| 输出速度 | 底栏净宽达到 380 时显示最近一次有效请求的 tok/s。浮层宽 280，展示最近 12 次读数、首 token 等待时间及本轮和会话均速。计时下限 500ms，输出下限 50 tokens |
| 提示缓存 | 输出速度与上下文之间显示 14 的计时图标，详情浮层宽 280。Claude 的时长取自主会话请求或该会话的缓存写入记录，原生 OpenAI 配置显示模型估算值。已过期且草稿涉及至少 20,000 个上下文 token 时，在输入框上方显示可关闭的提示。 |
| 已发送的提示词 | 超过 324 的内容收起到高 300，底部渐隐高 56，展开后可查看全文 |
| 压缩事件 | 横向分隔线中央的状态标签高 28，图标 14，有详情时可展开 |
| 运行提示 | 信息、警告和错误卡片圆角 10，水平内边距 14、垂直内边距 12。图标 16，与标题间距 10。标题字号 13、行高 20。详情保留换行，网页地址可点击 |
| 本轮结束 | 结束原因行最小高 24，图标 14，与文字间距 6。取消、输出受限和拒绝会标出原因，满 1 秒后附用时。运行中断可从最新一轮继续。[结束标签源码](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/entries/turn-end-tag.tsx) |
| 余额不足 | 历史消息中可展开和复制原始错误。输入框在当前模型的最近一轮余额不足时显示提示，支持重试和切换模型。钱包图标 16，图文间距 10，窄窗中操作可换行。[输入框提示源码](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/composer/out-of-credit-strip.tsx) |
| 服务错误与命令输出 | 登录失效、余额不足等错误在本轮结束处显示一次，活动页可查看原始事件。会话中的命令如果返回正文，照常展示回复。输入框的上下文用量取自模型请求。[Kettu 的错误与命令输出用例](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/agent-host/claude/connection.test.ts#L1353-L1414) |
| 分支状态 | 对话底栏净宽在 300 至 479 之间时收起分支名，保留同步计数、进行中的操作和冲突数。状态浮层宽 356，先显示 6 个变更文件和 5 个近期提交。提交行高 26，可同时展开多个提交，点击文件查看该次提交的补丁。上下键、Home 和 End 定位，左右键展开或收起。首次悬停 500 毫秒显示详情。右键或 Shift+F10 可复制 SHA、提交信息，已推送到 GitHub 上游的提交还可从菜单打开 |
| 分支选择 | 列表宽 300，搜索框高 32，分支行高 30；Option/Alt 点击分支可直接搜索 |
| 分支拉取请求 | 拉取请求位于工作区变更之后、提交之前。标题最多两行，状态徽标高 18，检查行高 24，进度分段高 4。检查按失败、待处理、通过排序，同类按名称排序。有正在运行的检查时每秒更新耗时。仅有待处理检查时每 60 秒查询，其余状态每 5 分钟查询。切换工作树目标时重新读取。标题、检查详情和比较链接可打开浏览器。[Kettu 的拉取请求区域](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/git/pr-part.tsx) |
| 侧栏拉取请求 | 将会话记录的 PR 按最近顺序列出，再附上已知的会话分支 PR，同一 URL 合并。徽标高 20、图标 13，多个 PR 显示数量，有未通过的检查时显示红点。悬停 400 毫秒在会话行右侧显示宽 340 的预览，单个 PR 展示详情，多个 PR 展示最多 8 条可点击链接，悬停任一条 400 毫秒在该行右侧显示详情。指针移入详情时保留列表，Escape 先关闭详情。已关联 URL 的详情也可在原工作树移除后读取。[Kettu 侧栏徽标](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/sidebar/pr-badge.tsx) |
| 会话顶栏拉取请求 | 当前工作树关联拉取请求时，在会话菜单后显示编号徽标，高 24、圆角 7、图标 13、间距 6。点击打开 GitHub，悬停 400 毫秒展示宽 340 的预览，包含状态、仓库、时间、标题、分支、检查和审查摘要、作者及改动统计。顶栏和分支弹层共享同一次查询，切换工作树或分支时根据当前目标重新读取。详情卡使用 GitHub 作者头像，共享按账号缓存。显示尺寸为 20，请求 64 像素图片。读取期间和头像不可用时以首字母代替。[Kettu 顶栏徽标](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/git/pr-bar-chip.tsx) |
| 创建拉取请求 | 分支弹层为未发布的分支提示先发布。表单默认选中目标仓库的默认分支，按分支名和待合并提交预填标题与说明。切换目标分支会更新提交数与文件数，支持创建草稿。需要推送新提交时在提交按钮旁提示，重试时沿用已完成的推送。创建成功后返回分支弹层，可打开 GitHub 查看结果。[Kettu 创建表单](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/git/git-dialogs.tsx#L626-L760) |
| Markdown 代码块 | 标题栏高 34，操作按钮 26，图标 13，默认字号 11.5、行高 19.55。首次随回复出现的代码保持展开。重开历史时，已闭合且超过 20 行的代码先显示 7 行。点击可展开或收起，复制取整块代码。[代码框](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/markdown/code-frame.tsx#L106-L120) |
| 后台任务通知 | 后台任务借用用户消息通道送达时，活动记录按来源显示「任务更新」和任务摘要。工具结果照常更新对应步骤，聊天里的用户消息保留原文。[Kettu 的后台任务用例](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/claude/connection.test.ts#L1603-L1627) |
| 流式回复 | 新增文字逐词渐显 420ms，常见中日韩文字逐字显示。相邻词最多间隔 10ms，同批末词在 200ms 内开始。进入已有回复时直接显示已收到的正文，减少动态效果时直接显示新字。撰写标签高 20，下方预留区共占 30；结束时标签用 150ms 渐隐，预留区延迟 120ms 后用 300ms 收起。[流式 Markdown](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/markdown/markdown-impl.tsx) |
| 撰写光标 | 正在生成的回复末尾显示 6 × 6 的主题色方点，圆角 1.5，离前文 4，基线抬高 0.1em。光标随段落、标题或最后一个列表项折行，每秒明暗交替一次。代码块、引用和表格结尾不显示光标。末尾附件与正文相隔 8，撰写标签位于附件上方。结束后光标消失，系统开启减少动态效果时光标静止。[末尾光标样式](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/styles/session.css#L231-L255) |
| 打开会话 | 等待滚动位置和内容总高度连续两帧相同，最多等 6 帧。助手正文按可见段落、标题、顶层列表项等内容块依次上移 4px 并渐显。嵌套列表随所属项一起出现，其他消息按行播放。每项用时 320ms，相邻开始时间最多相差 20ms，最后一项在 160ms 内开始。实时新增条目用 220ms，回滚已读记录时直接显示。Kettu 还有从 4px 到 0 的模糊过渡，FastVibe 尚未实现这项效果。[会话入场](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/thread-entrance.ts) |
| 运行状态 | 钟表显示整秒，一小时后显示小时和分钟。token 数取同一上下文在本轮开始前后的正增长量。搜索指示的中间一列每周期扫过两次。工作组的叠放图标为 14，单步图标为 12。[运行阶段与计数](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/turn-phase.ts) |
| 正文换行 | 普通段落、引用和列表保留作者输入的单个换行。同一条助手消息分多次送达时，独立传来的换行和缩进也计入正文。代码、公式和表格保留各自的 Markdown 结构。[Kettu 的 Markdown 配置](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/markdown/remark.ts) |
| 正文排版 | 对话里的助手正文与用户提问共用主题正文字色，思考过程使用次级文字色。一级和二级标题字号分别为正文的 1.33 倍和 1.1 倍，三级至六级沿用正文字号。四至六级标题使用次级文字色。引用左侧留白 14，编号列表使用等宽数字。[Kettu 的正文样式](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/styles/globals.css) |
| 正文块间距 | 相邻块取两侧外边距的较大值，首尾贴齐正文边界。引出列表的段落只留 0.4em，列表与后续段落间留 1.0667em。标题间距按各级标题自己的字号计算。 |
| 列表标记 | 无序列表使用直径 5 的圆点，嵌套层使用空心圈。以 15 的正文字号计，编号和圆点后的正文分别从 28、26 开始。无序列表套无序列表时再缩进 22。任务框为 16，勾为 10。 |
| 回复中的 GitHub 引用 | 项目关联 GitHub 仓库时，正文中的 `#12` 可打开该项目的条目。`owner/repo#12` 可跨项目打开。代码示例、已有链接和用户输入保持原文。[Kettu 的引用解析](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/markdown/github-refs.ts) |
| 回复中的命令栏 | Shell 代码自动折行，复制和运行按钮高 26。终端示例只提取以 `$ ` 开头的命令。命令在会话工作目录运行，可仅运行、放入终端编辑，或在退出后把状态和末屏输出发回会话。运行状态栏高 34，显示最近三行输出。消息列窄于 480 时操作收为图标。记录里的命令标签可重新打开此次运行的终端。[Kettu 命令栏源码](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/markdown/command-bar.tsx) |
| 阅读位置 | 后退和前进恢复首个可见条目及其行内偏移，窗口内最多保留 200 个会话的阅读位置。直接打开会话时跟随最新消息 |
| 阅读流式回复 | 在正文中选中文字时暂停自动跟随。新发出的消息或已送达的跟进消息会回到末尾。回看历史时顶部渐隐高 28，滚动前 96 像素内由透明渐显。[会话滚动源码](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/thread.tsx#L149-L168) · [顶部渐隐样式](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/styles/globals.css#L737-L763) |
| 跳到最新 | 距底部超过 40 时显示，按钮直径 34、底部留白 12、箭头 18。九点图标显示当前阶段，离开底部期间结束的回复保留完成或失败标记 |
| 会话查找 | 悬浮条高 36，距上缘 12、右缘 24。Enter 和 Shift+Enter 循环定位结果。命中行距窗格上下边缘至少 72 时保留阅读位置，靠近边缘或落在屏外时将其定位到窗格高度的三分之一处。[查找定位源码](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/find/find-in-session.tsx#L238-L269) |
| 会话大纲 | 至少两条提问、侧边留白至少 40 时显示。刻度高 2，悬停后按 10 间距展开，目录行高 32 |
| Markdown 表格 | 有长句的列独立换行，最小宽度 16em。路径等无断点内容保持单行。未指定对齐的纯数字列自动右对齐，作者的对齐语法保留。表头字号比正文小 2.5，表身小 1.5。横向溢出时，可继续滚动的一侧有宽 32 的渐隐。底栏高 32，与表格共用外框，显示行列数，支持复制和导出 CSV。[Kettu 表格源码](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/markdown/markdown-table.tsx) |
| 图表与公式 | SVG、Mermaid 提供预览与源码切换。显示公式按正文顺序编号，悬停提供 LaTeX 复制 |
| 回复中的文件引用 | 在正文中显示文件名和行号。文件图标宽 16，距文件名 6，行号使用次级文字色。点击引用会按该轮的工作目录打开文件并定位到引用行。复制整轮回复会保留 Markdown 链接。[文件引用](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/markdown/codex-citations.ts) · [文件链接](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/files/file-link.tsx) |
| Markdown 提示块 | 普通引用和列表内的引用均支持说明、提示、重要、警告和注意五种样式。左侧色线宽 2，文字距色线 14。正文保留原生选择和链接。[提示块](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/markdown/alert.tsx) |
| 回复中的图片 | 行内代码或本地链接首次提及的图片排在对应段落、列表项或表格下方。块内先写目录时，后续文件名相对于该目录解析。显式 Markdown 图片保留原位置。同一图片段最多展示前三张，三列间距 6，缩略图高 96、整组宽度上限 600。第三张上的 `+N` 表示其余图片数量 |
| 消息携带的图片 | 历史提问正文里的图片最大 240 × 160，助手回复里的内嵌图片最高 288，宽度随正文列收缩。连续图片按返回顺序换行，间距 6。点击图片可在查看器中翻阅。[提问正文](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/user-content.tsx#L32-L88) · [回复正文](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/basic.tsx#L179-L206) |
| 媒体查看器 | 全窗口遮罩，顶栏高 52、两侧翻页按钮 32。依会话顺序翻阅已发送的图片附件、正文、思考和工具里的图片，末尾接当前草稿图片。可播放的视频按同一顺序出现在查看器里。点击视频画面打开查看器，进度、音量、倍速沿用同一播放器。翻页会暂停视频，关闭时回到消息。适应窗口时四周预留 48，图片支持以 1.25 倍逐级缩放至 800%。[查看器源码](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/media/media-viewer.tsx) |
| 查看器转场 | 画面就绪后从消息或附件的实际位置放大，时长 300ms。裁切的缩略图平滑展开到完整比例。翻页时两页沿阅读方向移动 24 并交叉淡化。关闭时若缩略图至少有一半可见，画面收回到它的当前位置，否则用 120ms 淡出。顶栏与遮罩用 200ms 淡化。开启减少动态效果后使用淡化。[转场组件](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/media/viewer-stage.tsx) · [裁切和可见范围](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/media/viewer-motion.ts) |
| 回复操作 | 按钮 28 × 28，图标 16。指针进入正文列内的回复或焦点进入操作栏时，按钮在 140ms 内显现。底栏始终预留高度，复制后显示绿色确认图标 1.6 秒。分叉进行时，相应底栏持续显示进度。时间取自复制范围的最后一条回复，跟进消息在被接收时记下时间。[回复操作样式](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/styles/session.css#L259-L282) · [底栏数据](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/message-actions.tsx) |
| 已发送消息中的引用 | 可用的开头命令可点回当前输入框。文件、目录和链接使用高 22、最大宽 260 的行内标签；文件行号保留在名称后。已在正文出现的文件和目录只显示一次，图片仍在气泡上方保留缩略图 |
| 回复附带的文件和链接 | 标签高 24、最大宽 240、图标 12，与相邻附件间隔 6。图片、文件和链接按消息顺序换行。点击本地文件可定位原件，网页链接可打开，内嵌文件可另存。带文本的附件可展开阅读。工具详情使用 12 号文字显示文件名。[回复引用](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/user-content.tsx#L275-L316) |
| 音视频 | 消息、工具输出和段落里的本地文件引用共用内联播放器。macOS 默认使用 AVFoundation，Linux 和 Windows 使用 libmpv 2。音频宽度上限 420，视频上限 600 × 480，显示首帧并默认静音。进度条支持跳转，视频可切换 1、1.5、2 倍速，同一窗口只播放一项。文件名旁显示时长、大小和保存或定位原件的入口。[音频组件](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/media/local-audio.tsx) · [视频组件](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/media/local-video.tsx) |
| 工具目标 | 路径用等宽字，目录优先收缩以保留文件名。命令行显示首行，悬停可看完整命令。普通目标使用正文字体。[工具目标布局](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/tool-parts.tsx#L19-L47) |
| 已发送附件 | 在用户正文上方右对齐，最大占行宽 85%。附件间距 6，与气泡间距 8，图片缩略图 92 × 64。长消息超过 324 时折叠到 300，展开和收起耗时 180ms。[消息气泡](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/basic.tsx#L85-L110) · [正文折叠](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/clamp.tsx) |
| 思考摘要 | 每次宣布的新段落都保留为独立步骤。展开后的思考文字为正文字号的 88%，行高 1.55，使用次级色和斜体。同一条思考已有摘要时，后续原始思考增量仅出现在活动记录。历史回放沿用相同的分段顺序 |
| 自动重试 | 状态行高 30，图标 12、间距 8。运行时显示加载指示，有上报次数时展示次数。错误详情可展开，恢复输出后状态行转为历史记录 |
| 工具步骤 | 行高 30，图标底板 18、图标 12，名称与目标间距 8。独立步骤的箭头常显，组内箭头位于行尾。文件标题显示本轮工作目录下的相对路径。可见步骤转为失败时展开详情，手动收起后保持折叠 |
| 工具请求补充信息 | 字段依服务给出的顺序排列，标签列宽 132，行间距 12。五项以内的单选并排显示，更多选项收进菜单。多选、开关和日期直接在卡片操作。提交后可按原顺序展开实际回答。标签列宽 132，行间距 6，值可选中复制。外部页面卡显示站点和完整地址，收到完成通知后更新原卡片。[Kettu 表单组件](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/elicitation-card.tsx) |
| 审批结果 | 同一张卡从等待审批切换到决定摘要。等待审批的长计划先显示高 320 的正文预览，复制按钮始终复制完整计划。收到可关联的执行结果后，在卡头显示状态和耗时，展开可查看提案及实际命令、输出、媒体和补丁。[Kettu 的审批卡切换](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/tool-card.tsx#L118-L137) |
| 计划修订 | 审批请求里的计划按同一规划来源连续编号，批准后重新从第 1 版计数。退回计划可以附带修改意见，历史卡在折叠时仍显示该意见。紧接着提交的新版本默认显示「改动」，合并连续未改行，并可切回完整计划。输入意见时 Esc 退出输入框，Enter 发送非空意见。[Kettu 的计划卡](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/plan-card.tsx) · [版本规则](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/plan-revision.ts) |
| 工具耗时 | 运行时每 100ms 更新。完成后不足一秒显示毫秒。计时排除审批等待；历史记录使用已上报的耗时或起止时间，缺少依据时留空 |
| Git 活动 | Git 分支切换、提交、推送和工具输出中的新拉取请求作为独立行跟在工具步骤后。相邻记录用 24 的行高和 14 的图标。提交显示最近三条，点击七位短哈希可复制完整提交 ID。拉取请求在会话中去重，确认后在默认浏览器打开。[Kettu 的 Git 活动行](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/basic.tsx#L406-L529) |
| 推送后查询拉取请求 | 推送到 GitHub 时，工具没有输出 PR 链接的情况下，通过已登录的 GitHub CLI 查询当前分支，核对 PR 是本轮新建且仍对应原推送分支。查询结果可以在回合结束后补到原会话。[Kettu 推送后的查询逻辑](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/git/service.ts#L848-L873) |
| 计划的执行权限 | 支持在当前回合内实施的计划卡，用分段控件提供自动审核、允许编辑和编辑前询问。默认选中进入规划前的执行权限。点击「开始构建」后以选中的模式执行，审批摘要也显示该模式。[Kettu 权限选项](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/claude/permissions.ts#L152-L179) |
| 回合结束后的计划审批 | 成功完成的规划回合可留下待审批计划，重新打开会话仍可处理。实施会退出规划模式，沿用权限设置，并在同一会话中开始执行。继续计划时，附带意见才开启新的规划回合。发出普通新消息会撤回之前待处理的计划。[Kettu 的 Codex 连接](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/codex/connection.ts#L1215-L1297) |
| 折叠步骤组 | 标题行高 32，前置箭头 16。最近三类步骤各显示一次，图标底板 22、重叠 4，标题最长 36em。展开后首行上方留 2；独立步骤直接对齐正文。相邻的助手正文与已处理审批之间留 6 |
| 步骤组展开 | 第一次手动展开优先构建一屏步骤，下一帧补齐后续行。首屏各行依次上移 4 并渐显，开始时间相差 20ms，最多延后 160ms。详情区展开用时 320ms，收起时先淡出，再于 40ms 后开始折叠。 |
| 工具执行摘要 | 同组工具带有助手生成的摘要时，折叠标题按调用顺序显示各段摘要一次，并省略读文件、搜索及网页读取的计数。编辑和命令仍显示各自的统计。摘要更新既有步骤，已保存的摘要也会在打开历史记录时显示。[Kettu 步骤组](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/run-group.tsx#L159-L195) |
| 工具详情 | 思考、命令、结果与补丁分别按 180、200、320、480 的实际排版高度收起。超出不多于 24 时显示全文，折叠区底部渐隐高 56。展开与收起的高度过渡为 180ms，系统开启减少动态效果时直接切换。长命令和补丁折叠后只构建参与预览的行。[Kettu 的折叠组件](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/clamp.tsx) |
| 工具结果 | 正文 13，行高为字号的 1.55 倍。文本、引用和图片保留返回顺序。每段结果文本可单独复制，复制代码时保留缩进并去除围栏和行号。文件摘录从记录的行号开始显示 |
| 工具失败 | 同一条 MCP 错误在 Codex 和 Claude 的结果区使用相同的 Markdown 排版。工具附带部分输出时保留该输出和错误原因，重复发送的原因只显示一次。[Kettu 的 MCP 结果映射](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/agent-host/codex/mapper.ts#L204-L224) |
| 工具结果里的代码与补丁 | 文件摘录随结果区显示，复制按钮在区标题旁。代码字号 12、行高 20，行号从区左缘开始，列宽至少 18，并随末行位数增加。超过 20 行的摘录保留前 7 行，可以展开全文。文件补丁延伸到卡片两侧，历史路径相对于该轮的工作目录。 |
| 本轮文件变更 | 卡片内边距 8，文件行高 30，按变更行数从多到少显示前三个。点击文件展开记录的补丁。提交面板预选本轮在当前工作树仍有变更的文件 |
| 字体 | 界面 Inter，基础字号 13；等宽 JetBrains Mono |
| 画布 | 浅色 `#FFFFFF`，深色 `#141416` |
| 侧栏 | 浅色 `#F8F8F8`，深色 `#0E0E10` |
| 正文 | 浅色 `#1F1F1F`，深色 `#E6E6E7` |
| 浮层 | 浅色 `#FFFFFF`，深色 `#212124` |

消息层使用同一套用户消息、助手正文、思考、工具、计划、审批与任务组件。根会话的标识只用于归属判断。流式更新与历史回放均由核心投射成相同的消息行。Codex 发出空的完成快照时保留已收到的正文；轮次快照补充最终文本、阶段或引用时更新原消息。完整事件记录可从会话详情的活动页查看。

可见窗格监听各自工作树的 Git 元数据与共享引用。在终端切换分支或更新引用时，底栏和已打开的分支菜单同步刷新。多个窗格显示同一工作树时共用监听，最后一个窗格离开后释放。短时间的多次写入合并为一次刷新。[Kettu 仓库监听](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/agent-host/git/watch.ts)

上下文底栏、用量浮层与会话详情共用当前请求的读数。切换工作目录、模型或原生会话后按新来源取数。继续同一会话时，可沿用同一模型最近实测的容量，已占用 token 随新请求更新。

输入框底栏的普通项目图标为 16px，工作树为 13px。在宽度有限时项目名优先收缩，新会话仍可辨认助手和工作树选项。上下文图按累计 token 数分配 216 格，有空间时每个非零分类至少占一格。悬停分类查看占比，点击分类在原处切换明细。未提供分类用量的工具或文件列表单独展示。[底栏样式](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/styles/affect.css#L4707-L4772) · [上下文明细](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/composer/usage.tsx#L475-L555)

Claude 可以在同一条助手消息下逐块发送完成快照。思考和正文沿用各自在消息中的位置。重复投递、整条快照和最终结果回传共用这些内容块。

助手的进度说明、阶段性答案与最终答复按到达顺序显示为正文。同一条消息的流式片段共用一段 Markdown，相邻工具和思考步骤可以展开。完成和重开会话时沿用相同顺序。相邻正文间距为 14，工作行与正文间距为 6，新轮次间距为 22（逻辑像素）。用户输入保留原文，沿用旧版 FastVibe Electron 的复制行为，有明确最终答案时优先复制最终答案。[Kettu 消息分组](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/thread-items.ts#L121-L147) · [消息间距](https://github.com/KettuAI/Kettu/blob/78111d91a3efdb9e7321de8d9aab15141f89a2ca/src/renderer/src/features/session/thread.tsx#L296-L309)

GPUI 的主题 token 在 `crates/fastvibe-app/theme.json`，原生窗口与逻辑长度的换算在 `crates/fastvibe-app/src/layout.rs`。字体随应用分发，各字体目录附有原许可证。

## 早期探索记录

下文保留第一版根据官方截图作出的观察与估算，用于追溯当时的设计决策。涉及颜色、尺寸和交互时，以本页的当前基准与产品实现为准。

颜色值标注说明:

- **实测**:从官方截图逐像素采样所得,可信。
- **推定**:截图反锯齿采样或目测标定的近似值,实现后以人工目验微调。

---

## 1. 设计总纲:六条机制

Kettu 的"好看"不是装饰堆出来的,是六条可复制的系统性机制:

1. **暖色纸感基底**:浅色模式用带黄调的米白画布,卡片才是纯白;
   深色模式按表面层级逐级提亮的灰阶阶梯(非单色平涂)。
2. **单一强调色纪律**:全应用只有一个品牌橙,只出现在品牌标识、
   "等待用户"状态、数据可视化三处;红/蓝/绿三色几乎只出现在
   审批决策瞬间;其余一切都是灰阶。
3. **状态即界面**:每个会话行携带彩色状态点 + 时长 + 状态文案,
   侧栏直接回答"什么在等我"。
4. **排版节奏**:大写小号灰字做区块标题;时长/计数一律等宽数字;
   代码用低饱和语法高亮。
5. **发丝线 + 大圆角 + 软阴影**:窗格间只用 hairline 分隔,无重装饰。
6. **审批是核心组件**:diff 内嵌展示、三按钮语义配色、按钮内嵌键位提示。

以下所有规格都是这六条机制的落地。

---

## 2. 配色系统

### 2.1 Kettu 观察色板(基准)

| 用途 | Light | Dark | 来源 |
|---|---|---|---|
| 画布(窗口底) | `#F5F3EF` | `#111111` | 实测 |
| 侧栏 | `#F8F8F8`(毛玻璃,我们用实色近似) | `#0E0E10` | 实测 |
| 卡片 / 输入框表面 | `#FFFFFF` | `#1C1C1E` | 实测 |
| 再升一层(浮层/hover) | — | `#232325` / `#2B2B2D` | 实测 |
| 品牌橙(品牌/等待状态/数据) | `#F75714` | `#FD6E25`(暗场提亮) | 实测 |
| 审批-拒绝(红) | ≈`#C9564A` | 同系提亮 | 实测偏灰,推定校正 |
| 审批-允许一次(蓝) | ≈`#4F88D7` | ≈`#7792C0` | 实测(反锯齿,略偏灰) |
| 审批-总是允许(绿) | ≈`#62A576` | 同系提亮 | 实测(同上) |
| 正文墨色 | ≈`#1F1E1B`(暖黑) | ≈`#EDEDEA` | 推定 |
| 发丝边框 | ≈`#E7E4DE` | ≈`#262628` | 推定 |

要点:**深色模式的 `#111111 → #1C1C1E → #232325 → #2B2B2D` 就是 Apple
深色灰阶梯**,这是它显得 native 的关键;橙色在 dark 下必须单独提亮。

### 2.2 theme.json 映射(GPUI Kit 既有 token 词表)

现有 `crates/fastvibe-app/theme.json` 直接换肤(蓝主色 → 弃用)。**权威
文件是 theme.json 本身**;下面两个 JSON 是当时的设计稿,实际值以其为
准——已追加本节未列出的 `info`/`success`/`warning`(状态三色,见 §2.3)
与 `title_bar.background` 键:

**FastVibe Light**

```json
{
  "name": "FastVibe Light",
  "mode": "light",
  "radius": 10,
  "colors": {
    "background": "#f5f3ef",
    "foreground": "#1f1e1b",
    "popover.background": "#ffffff",
    "popover.foreground": "#1f1e1b",
    "primary.background": "#1e1d1a",
    "primary.foreground": "#ffffff",
    "secondary.background": "#f1efea",
    "secondary.foreground": "#4a4843",
    "muted.background": "#efede8",
    "muted.foreground": "#8a877f",
    "accent.background": "#ebe8e2",
    "accent.foreground": "#1f1e1b",
    "danger.background": "#c9564a",
    "danger.foreground": "#ffffff",
    "border": "#e7e4de",
    "input.border": "#e2dfd8",
    "sidebar.background": "#f8f8f8",
    "sidebar.foreground": "#1f1e1b",
    "sidebar.accent.background": "#eceae5",
    "sidebar.accent.foreground": "#171613",
    "sidebar.border": "#e7e4de"
  }
}
```

**FastVibe Dark**

```json
{
  "name": "FastVibe Dark",
  "mode": "dark",
  "radius": 10,
  "colors": {
    "background": "#111111",
    "foreground": "#ededea",
    "popover.background": "#1c1c1e",
    "popover.foreground": "#ededea",
    "primary.background": "#2e2e30",
    "primary.foreground": "#f0f0ee",
    "secondary.background": "#262628",
    "secondary.foreground": "#d6d6d3",
    "muted.background": "#232325",
    "muted.foreground": "#8e8e93",
    "accent.background": "#2b2b2d",
    "accent.foreground": "#ededea",
    "danger.background": "#e06256",
    "danger.foreground": "#ffffff",
    "border": "#262628",
    "input.border": "#2e2e30",
    "sidebar.background": "#0e0e10",
    "sidebar.foreground": "#ededea",
    "sidebar.accent.background": "#1c1c1e",
    "sidebar.accent.foreground": "#f5f5f3",
    "sidebar.border": "#262628"
  }
}
```

注意两条纪律:

- **`primary` 是中性墨色,不是橙**。Kettu 的主按钮(发送/停止圆键)是
  黑/白中性色;橙色不属于按钮体系。
- **`accent` / `sidebar.accent` 是中性灰 pill,不是橙**。橙色只通过
  扩展 token 出现在状态点等语义位置(见 2.3)。
- `radius` 从 8 → 10;composer 等大容器在组件层用更大的圆角
  (GPUI Kit 的 `rounded_lg` 级别以上),不靠全局 radius 硬拉。

### 2.3 状态三色的落地(实际实现)

GPUI Kit 的 theme 词表**原生支持** `warning.background`(橙)/
`info.background`(蓝)/ `success.background`(绿),所以状态三色直接
进 `theme.json`,不设独立色板文件——色值只存在于 theme.json 一处。
`crates/fastvibe-app/src/ui/palette.rs` 只做语义映射,不含裸色值:

- `status_color(SessionStatus, cx)`:`WaitingForYou→warning`、
  `Running→info`、`Failed→danger`、`Idle→muted_foreground`;
- `status_dot(status, cx)`:8px 圆点;
- `tint(color, alpha)`:同色低透明度 wash(语义按钮底色);
- `elapsed_label(started_ms, now_ms)`:等宽时长文案。

`SessionStatus` 枚举与 `session_status(state, run_in_flight, has_pending)`
推导在 `presentation.rs`(纯函数,集成测试
`session_status_ranks_waiting_over_running_and_running_over_failure`
钉住优先级:waiting > running > failed > idle)。

### 2.4 色彩使用规则(审查清单)

| 颜色 | 允许出现的位置 | 禁止出现的位置 |
|---|---|---|
| 品牌橙 | 品牌行、"等待输入"状态点、环形进度、眉标 | 普通按钮、边框、正文 |
| 蓝 | 运行中状态点、"Allow once"按钮 | 装饰、标题 |
| 绿 | 完成状态点、"Always allow"、diff 新增 gutter | 装饰 |
| 红 | "Deny"、错误/diff 删除 gutter | 非错误场景 |
| 灰阶 | 其余一切 | — |

任何时刻屏幕上高彩度元素应只有一个焦点(通常是"等待你的会话")。

---

## 3. 窗口结构解剖

三段式骨架(与现有 `App` 渲染树一一对应):

```
┌──────────┬──────────────────────────────────────┐
│ 侧栏      │ 会话窗格 × N(发丝线分隔)              │
│ ┌──────┐ │ ┌──────────────────────────────────┐ │
│ │红绿灯行│ │ │ 标题行: agent图标+会话名+进度chip │ │
│ │品牌行  │ │ ├──────────────────────────────────┤ │
│ ├──────┤ │ │ transcript(时间线)              │ │
│ │搜索⌘K │ │ │  … 内嵌审批卡 / 问题卡 …        │ │
│ │主导航  │ │ ├──────────────────────────────────┤ │
│ ├──────┤ │ │ 浮动 composer 卡片                │ │
│ │Projects│ │ ├──────────────────────────────────┤ │
│ │ ├ 项目 │ │ │ 上下文条:设备·项目·分支·ctx%环 │ │
│ │ │ └会话│ │ └──────────────────────────────────┘ │
│ └──────┘ │                                       │
└──────────┴──────────────────────────────────────┘
```

- **侧栏**(现有:ui.rs 的 sidebar 区 + `sidebar_heading`):红绿灯行 +
  品牌行是窗口 chrome(维持 `TitleBar::window_options()` 约定);搜索框
  右侧加 `⌘K` 键位 chip;主导航项带右侧计数徽标;`Projects` 区头改为
  大写小号灰字;会话行加状态点(见 4.1)。
- **会话窗格**:标题行左(agent 图标 + 截断标题 + `…`),中间放
  **进度 chip**(当前 run 步骤 "1/4" + 转圈),右侧一排 icon button
  (现有 `icon_button` 复用)。
- **composer 浮动卡片**:底部不贴边的圆角大卡片;左下 `+` 与
  "Ask before edits" chip;右下模型/思考级别选择器 + **圆形墨色主键**
  (空闲=发送 ▶,运行中=停止 ■)。
- **上下文条**:composer 卡片下的一行微元数据:
  `🖥 This Mac · 📁 <project> · ⎇ <branch> · ⟳ · ······ 3% context`
  等宽数字;右侧上下文占用用小环形图(track 用 `ring_track`,
  fg 用 `accent_orange`)。第一版可先做 项目 + 会话名 + 上下文%,
  分支信息等 core 暴露后再接。
- **多窗格**:窗格间 1px `border` 发丝线,无阴影无双层描边。

---

## 4. 核心组件规格

### 4.1 会话状态点系统(优先级最高,单点收益最大)

三态映射(presentation 层推导,可单测):

| 状态 | 颜色 | 语义 |
|---|---|---|
| `WaitingInput` | `accent_orange` | 等你审批/回答 —— 全 app 唯一高彩度 |
| `Running` | `status_running` | 工作中 |
| `Idle` / `Done` | `status_done` 或 `muted_foreground` | 完成/空闲 |

呈现规则:

- 侧栏会话行右侧 8px 圆点(现有会话行结构上加);
- 窗格标题行左侧小圆点同色;
- transcript 状态行:`● 4m 32s · Waiting for your approval`
  (点用状态色,文案与时长用 `muted_foreground` 等宽数字)。

### 4.2 审批卡(permission card)

transcript 内嵌卡片,不是弹窗:

```
┌─ popover.background、border 发丝线、radius lg ──────┐
│ diff 视图:行号灰、左侧 2px 绿 gutter(新增)/红(删) │
│ 底部右对齐三按钮:                                    │
│  [✕ Deny  ⌫Esc]  [✓ Allow once ⏎]  [✓ Always allow] │
│   红(文字+淡红底) 蓝(文字+淡蓝底)  绿(文字+淡绿底)│
└──────────────────────────────────────────────────────┘
```

- 三按钮文字色 = `danger` / `allow_once` / `always_allow`,
  底色 = 同色低透明度 tint;**键位提示是按钮内的小 chip**
  (`Esc`、`⏎`,muted 底 + 等宽小字),这是"一键审批"肌肉记忆的关键。
- 键位绑定走现有 `ui/interactions.rs` 的响应通道。

### 4.3 问题卡(question card)

agent 提问收敛为结构化选项卡:

- 卡头:agent 图标 + 问题标题 + `● Waiting for you`(橙点);
- 选项行:编号圆(1/2/3,等宽)+ 粗体选项名 + muted 描述,每行独立
  可点边框行;
- 卡尾:`Pick one, or type your own` + `Skip`(muted);
- 多问题逐个呈现、答案一起发送(现有 Interaction 机制已支持)。

### 4.4 diff / 代码块

- 容器:popover 白卡 + 发丝边框;行号列 muted;**左侧 2px 语义
  gutter 条**(新增绿/删除红)替代整行底色染色;
- 语法高亮:低饱和(关键词暖灰橙、函数蓝灰、注释斜体灰),
  不使用高饱和大色块;
- 等宽字体 + 行高 ≥ 1.5。

### 4.5 排版细则

- 区块小标题("Projects" 级):大写、11px、`muted_foreground`、
  加宽字距;
- 一切时长/计数/token 数/百分比:**等宽数字**(tabular);
- 正文行高 ≥ 1.6;用户消息气泡 = `secondary.background` 圆角块;
- 眉标样式(可选,用于空态/欢迎页):大写橙色小字 + 大号墨色标题。

### 4.6 图标

维持 AGENTS.md 既有约定:HugeIcons 描边风格 + `AppAssets` 供给 +
`assets/brand` 品牌 tile。Kettu 的图标语言(细描边、小尺寸、全灰)
与现有方向一致,无需更换素材体系。全灰原则:图标一律
`foreground`/`muted_foreground`,禁止彩色图标(状态点除外)。

---

## 5. 明暗模式

- 跟随系统(`is_dark()` 分支),两套主题共用同一 token 结构;
- 切换是**整窗同帧**变化,不做单组件过渡;
- 橙、蓝、绿在 dark 下统一用 palette 的提亮变体;
- dark 下禁止纯黑 `#000` 与纯白 `#FFF` 文字之外的纯白填充。

---

## 6. 落地路线(映射到现有代码)

| 阶段 | 内容 | 触及文件 | 验证 |
|---|---|---|---|
| P0 | theme.json 换肤 + `ui/palette.rs` 新建 | `theme.json`、`src/ui/` | `cargo check -p fastvibe-app` + 目验 |
| P1 | 会话状态点系统 + 行样式(pill/截断/徽标) | `ui.rs`(sidebar 区)、`presentation.rs`(`SessionStatus` 推导 + 单测)、`controller.rs`(状态来源) | `cargo test -p fastvibe-core`、目验 |
| P2 | composer 重构:浮动卡片 + 圆形主键 + 上下文条(先 项目/会话/ctx%) | `ui.rs` 底部区 | 目验 |
| P3 | 审批卡 + 问题卡(diff gutter、三语义按钮、键位 chip) | `ui/transcript.rs`、`ui/interactions.rs` | 目验 + interactions 单测 |
| P4 | 排版细节:大写区头、等宽数字、进度 chip、hairline 巡检 | `ui.rs`、`ui/transcript.rs`、`ui/catalog.rs` | 目验 |

每阶段收尾跑:`cargo fmt --all -- --check`、`cargo check -p fastvibe-app`、
`cargo test -p fastvibe-core`。UI 行为按 AGENTS.md 由用户人工目验,
不做 UI 自动化。

### 目验基准(每阶段对照)

1. 屏幕上除状态点外无高彩度元素;
2. 深浅两模式分别截屏,与 Kettu 对应截图并排对比:画布色温、
   层级阶梯、圆角/发丝线一致;
3. 会话列表一眼可答"哪个在等我";
4. 审批卡三键可纯键盘完成,键位提示可见。

---

## 7. 源码对照

消息正文和用户气泡可对照 [basic.tsx](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/entries/basic.tsx) 和 [session.css](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/styles/session.css)。

会话内查找、左侧大纲和 Markdown 各有独立组件及解析逻辑。FastVibe 使用自己的原生组件、品牌与图标。[会话查找](https://github.com/KettuAI/Kettu/tree/v0.1.9/src/renderer/src/features/session/find) · [大纲](https://github.com/KettuAI/Kettu/tree/v0.1.9/src/renderer/src/features/session/outline) · [Markdown](https://github.com/KettuAI/Kettu/tree/v0.1.9/src/renderer/src/features/session/markdown)

输入框的上下文弹层对照 Kettu v0.1.9 的用量组件。会话 token、账户额度和重置时间分别使用对应的数据源。[usage.tsx](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/session/composer/usage.tsx) · [plan-usage.ts](https://github.com/KettuAI/Kettu/blob/v0.1.9/src/renderer/src/features/sidebar/plan-usage.ts)
