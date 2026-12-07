# ZiDevTools 任务历史检查

在 Studio 插件管理启用此包并授权文件读取。在工具中心搜索「ZiDevTools 任务历史检查」，选择并明确共享一份 ZiDevTools v1 任务历史 SQLite 静态副本，再执行检查。

检查统计已保存的完成、失败与取消记录，并显示总耗时和单次最长耗时。两项耗时以毫秒表示。单份副本最多 128 KiB、1000 条记录。数据库须能独立打开。结果只包含汇总信息，原副本保持原样。

独立版实时任务、记录管理和运行状态仍由原生任务中心处理。

## 构建和验证

复用 SQLite 浏览器的锁定 SQLite 3.46.0 和 Zig 0.15.2，运行 `python scripts/build_table_sqlite_wasi.py --package zi-sqlite-browser-wasi --zig <zig.exe> --sqlite-source <sqlite3.c> --work <可写缓存目录>`。候选使用 `wasm32-wasip1/plugin/task-history-preview.wasm`。运行 `scripts/verify_task_history_plugin.py`，提供 Windows Worker、它的 SHA-256 以及实际模块，再用 `scripts/package_task_history_plugin.py` 冻结通过的模块和独立收据。
