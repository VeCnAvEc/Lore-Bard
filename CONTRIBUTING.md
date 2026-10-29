# Как участвовать

## Окружение

- Rust stable (`rustup`), Node.js 20+, git.
- UI из `web/dist` встраивается в бинарник при компиляции, поэтому сначала собираем web:

```sh
cd web && npm ci && npm run build && cd ..
cargo build
```

## Перед коммитом

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
cd web && npm run build     # если трогали UI (там же проверка типов через tsc)
```

То же самое гоняет CI (`.github/workflows/ci.yml`) на Linux, Windows и macOS.

## Тесты

- `crates/lorebard-core/tests/` — интеграционные тесты ядра на временных папках (`tempfile`):
  frontmatter, util, workspace, graph, brief, scan, registry.
- `crates/lorebard-cli/tests/e2e.rs` — запускают собранный `lore` (`CARGO_BIN_EXE_lore`), включая MCP-сервер по stdio.
- Тесты никогда не трогают настоящие `~/.lore`, `~/.claude`, `~/.codex`: реестр проектов переносится
  через `LORE_HOME`, а `LORE_ROOT` / `LORE_PROJECT` / `LORE_AGENT` в e2e-тестах сбрасываются.
  Новые пути в домашней папке тоже делайте переопределяемыми.
- Тесты, меняющие переменные окружения процесса, держите в отдельном файле `tests/*.rs` одной функцией —
  тесты внутри бинаря идут параллельно.

## Стиль

- `rustfmt.toml`: ширина 120. Код короткий, doc-комментарии — там, где помогают.
- Всё работает офлайн: никаких облачных API и скачиваний в рантайме.
- Тексты CLI — на английском, UI — на русском.
- Коммиты — маленькие и осмысленные; форматирование отдельным коммитом.

## Релиз

Тег `vX.Y.Z` → `.github/workflows/release.yml` собирает `lore` под linux x86_64, windows x86_64,
macOS arm64/x86_64 со встроенным UI и прикладывает архивы к GitHub Release.
