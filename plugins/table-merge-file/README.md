# 两表合并（文件）

在工具中心选择左连接、内连接、按行追加或按行号拼列。分别选择并确认左表和右表，独立指定 CSV、TSV 或 JSON 格式，运行后可分别确认保存 CSV 和列式 JSON。此包沿用独立版表格解析与连接规则。匹配按值和类型比较，空关联列选择各自首列，精确列名优先于去除首尾空格的名称。JSON 保留可表示的 64 位整数。输出报告保留匹配、未匹配、重复键及重名列统计。零行结果保留表头。现有两表草稿工具继续使用原 8 KiB 输入合同。

每份输入文件的容量为 65,536 UTF-8 字节，列名最多 1,024 UTF-8 字节，CSV 和 JSON 各最多 262,144 字节。原生表格核心仍限制 10,000 行和 128 列。重复键扩大规模时会拒绝整个结果。该预览采用 Studio 独立 Worker 的 64 MiB 内存、100M 燃料和 5 秒时限。密集的短行或大量重复键可能先达到执行或结果上限，超限时不会生成部分文件。结果 JSON 仅含有界元数据，附带两份原始结果资源。

## 接口

包 ID 为 `com.zicode.devtools.table-merge-file`，四项 capability ID 以 `devtools.table-merge-file.` 开头，尾部分别为 `left`、`inner`、`append` 和 `columns`。要求 `resource.wasi.table-merge.v1 =1.0.0-preview.1`、资源类型及输出 schema。输入采用 `resource.wasi.input.draft2`，资源索引 0 为左表，1 为右表。输出采用 `resource.wasi.output.draft1`，资源索引 0 为 CSV（MIME 编号 23），1 为列式 JSON（编号 28）。

两张表分别使用可信 Studio 父界面的确认资源，Worker 收到快照和选项。用户取消、撤销授权、改动或选择另存由 Studio 负责。模块不接收路径，也不具备网络、持久化或任意文件访问能力。

## 验证

`cargo test --locked -p zi-table-core -p zi-table-merge-file-wasi` 执行定向原生回归。使用 `cargo build --locked --profile plugin --target wasm32-wasip1 -p zi-table-merge-file-wasi` 生成模块。随后运行 `python scripts/verify_table_merge_file_plugin.py --worker <包含此 profile 的 Windows Studio EXE> --module <WASM 路径> --evidence <新回执路径>`。固定夹具验证两种结果的字节与摘要、四种操作、混合格式、输入大小边界、错误时没有输出及整数保真。完整 Studio 安装和资源生命周期的验收在 [#1226](https://github.com/ax2/zicode-studio-desktop/issues/1226) 跟踪。
## 提供方阶段验证

2026-12-11 的 Windows 定向原生测试通过 16 项。新适配器的原生与 wasm32-wasip1 严格 Clippy 均通过。优化 WASI 模块通过 Node WASI 合成资源接口的 11 个正反例，包含两侧各 65,536 字节的有效文件，输出 CSV 131,063 字节及列式 JSON 131,101 字节。此项证明适配器与资源 ABI 的行为，Windows Studio 的实际燃料和完整资料生命周期以真实 Host/Worker 回执为准。
最终 Windows Worker 的 14 个固定用例全部通过，其中 8 个同时对照两种导出的完整字节，6 个拒绝没有生成文件资源。每侧各 65,536 字节的样本获得 CSV 131,063 字节和列式 JSON 131,101 字节。每侧 2,500 行全匹配、每侧 5,000 行零匹配通过；每侧 7,000 行的 56,009 字节文件因计算预算耗尽被拒绝。现有 10M 通用预算下的大文件失败作为调试基线保留。真实 Studio 的授权、取消和原件保护由原 Issue 验收。