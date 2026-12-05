# AGENTS.md

## 构建与部署

- 版本号形式 `yyyy.MM.dd-N`：日期为发版当天，`N` 是当日第几个发版构建，从 1 开始；写在 `Cargo.toml` 的 `version`，标签为 `v<版本>`。
- 构建与测试：`cargo build --release`、`cargo test`，提交前跑 `cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings`。
- `.prototype/` 是已退役的 .NET 实现，不参与构建，也不进版本库。
