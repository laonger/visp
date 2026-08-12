---
name: rust-tag
description: |
  为 Rust 项目创建 annotated git tag 并发布。触发词：打 tag、发布版本、create release、make tag、发版。
  Use ONLY for Rust projects with Cargo workspace (Cargo.toml with version field).
  Do NOT use for JavaScript/Python/Go/other language projects.
---

# rust-tag: Rust 项目打 tag 发布流程

## 前置条件

- 本地 `master`/`main` 分支已包含所有要发布的提交
- 质量门禁已通过（`cargo test && cargo clippy -- -D warnings && cargo fmt -- --check`）

## 步骤

### 1. 检查工作区干净

```bash
git status --porcelain
```

- 输出为空则继续
- 不为空则提示用户先 `git commit` 或 `git stash`

### 2. 确认版本号

```bash
# 从 workspace Cargo.toml 读当前版本
grep '^version' Cargo.toml | head -1

# 列出最近 5 个 tag
git tag --sort=-creatordate | head -5
```

- 读到的 `version` 就是要打的 tag（`v{version}`）
- 如果该 tag 已存在，报错停止，提示用户先升级版本号

### 3. 统计变更

```bash
git log "$(git describe --tags --abbrev=0 2>/dev/null)"..HEAD --oneline
```

- 如果输出只有 bump commit，提示用户没有实质变更，请确认是否继续

### 4. 拟定 tag message → 用户审核

参考上一个 tag 的 annotation 风格：

```bash
git tag -l "$(git tag --sort=-creatordate | head -1)" -n99
```

格式示例：

```
v{version} — 简短标题

修复：
  - 条目1
  - 条目2

涉及文件：file1, file2
```

展示给用户，等待确认。

### 5. 打 tag

```bash
git tag -a "v{version}" -m "{message}"
```

### 6. 确认推送

询问用户是否推送到远程。

- 是 → 继续步骤 7
- 否 → 结束（告知用户 tag 已在本地，需要时手动 `git push origin v{version}`）

### 7. 推送

```bash
git push
git push origin "v{version}"
```

### 8. 版本号自增（准备下一个迭代）

- 询问用户新版本号，提供建议值（当前版本号次号 +1，如 `0.3.3` → `0.3.4`）
- 提供跳过选项（不想自增时可选）
- 用户确认后：
  1. 写入 workspace `Cargo.toml` 的 `version` 字段
  2. `cargo check` 验证
  3. `git commit -m "chore: bump version to x.y.z"`（不打 tag）
  4. 告知用户版本号已更新，下次发布时使用此版本打 tag
