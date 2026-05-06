# NetWatch 开发规范

## 代码检查与格式化

每次修改代码后，按顺序执行以下命令：

```bash
# Rust 代码格式化
cargo fmt

# Rust 静态分析
cargo clippy

# 前端代码格式化
npx prettier --write .
```

## 编译检查

```bash
cargo check
```
