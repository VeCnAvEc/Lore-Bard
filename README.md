# Lore Bard 🪕

> Бард, который помнит сагу твоего проекта и пересказывает её каждому новому агенту. CLI: `lore` (`lore tell` — то же, что `lore brief`).
Память проекта для AI-агентов. Один **context-репозиторий** (md + git) хранит знания о приложении,
которое живёт в нескольких репах (back, front, admin…): карту модулей, их зависимости и лог каждого
изменения — запрос, причина, что поменяли. Claude Code и Codex читают и пополняют его сами.

```
socialorbit-context/            ← отдельный git-репозиторий, синхронизируется между компами
├── lore.toml                ← проект + список code-реп
├── modules/back/auth.md        ← doc модуля (frontmatter: summary, paths, depends_on, tags)
├── log/2026/10/2026-10-29-1155-fix-login-redirect-loop.md   ← одна запись = одно изменение
├── decisions/                  ← длинные архитектурные заметки
└── .lore/local.toml         ← пути к чекаутам на ЭТОМ компе (в .gitignore)
```

## Сборка

```sh
cd web && npm install && npm run build && cd ..   # UI встраивается в бинарник
cargo install --path crates/lorebard-cli           # → `lore` в PATH
```

> Windows Smart App Control иногда блокирует свежесобранные build-скрипты (`os error 4551`
> или `can't find crate for clap_derive`). Лечится `cargo clean -p <crate>` и повторной сборкой.

## Быстрый старт

```sh
lore init socialorbit-context --description "Social media scheduler"
cd socialorbit-context
lore repo add back  --path ../socialorbit-back     # url и стек определятся сами
lore repo add front --path ../socialorbit-front
lore repo add admin --path ../socialorbit-admin
lore scan              # находит модули (Cargo/npm workspaces с зависимостями, или папки src/*)
lore serve --open      # граф модулей в браузере
lore install           # skill для Claude Code + секция в ~/.codex/AGENTS.md
git remote add origin … && lore sync
```

На другом компе:

```sh
lore clone git@github.com:me/socialorbit-context.git
lore -p socialorbit repo path back ~/code/socialorbit-back
```

Дальше `lore` сам понимает проект по текущей папке — в том числе изнутри любой code-репы.

## Команды

| | |
|---|---|
| `lore brief [-m back/auth]` | ввод в курс дела для агента: репы, карта модулей, последние изменения, фокус-модуль с историей |
| `lore log --kind fix --title … -m back/auth --request … --reason … --changes …` | записать изменение (`--stdin` / `--body-file` для длинного текста) |
| `lore module list / show / set / path` | читать и обновлять docs модулей |
| `lore search <слова>` | поиск по докам и логу |
| `lore changes [-m id]` | лента изменений |
| `lore graph [--json]` | граф зависимостей |
| `lore serve` | web UI на :7420 |
| `lore mcp` | MCP-сервер (stdio) |
| `lore sync` | commit + pull --rebase + push context-репы |
| `lore ingest [repo] [--since дата_или_sha] [--dry-run]` | новые коммиты code-реп → черновики записей (`draft,ingested`); маркер в `.lore-state/ingest.toml` (коммитится) |
| `lore stale [--json]` | модули, чей код менялся после обновления их doc (`updated:` во frontmatter) |
| `lore doctor [--json]` | проверка базы: битый frontmatter, неизвестные модули, висячие `depends_on`, дубли коммитов…; exit 1 при ошибках |
| `lore projects` / `root` | известные на этом компе проекты / какой выбран |

Виды записей: `fix`, `feature`, `refactor`, `decision`, `incident`, `note`.

## Агенты

- **Claude Code**: `lore install --claude` кладёт skill в `~/.claude/skills/lore/`.
  MCP по желанию: `claude mcp add lore --scope user -- lore mcp`.
  `lore install --hooks` добавляет Stop-hook (`lore hook stop`) в `~/.claude/settings.json` (или `--claude-dir` / `LORE_CLAUDE_DIR`):
  агент не закончит работу, пока незаписанные коммиты/правки репы не попали в лог.
- **Codex**: `lore install --codex` дописывает секцию в `~/.codex/AGENTS.md`; MCP — в `~/.codex/config.toml`:
  `[mcp_servers.lore] command = "lore" args = ["mcp"]`.

MCP-инструменты: `lore_brief`, `lore_list_modules`, `lore_get_module`, `lore_search`,
`lore_recent_changes`, `lore_log_change`, `lore_upsert_module`, `lore_doctor`, `lore_stale`.

## Устройство

- `crates/lorebard-core` — модель, парсинг md/frontmatter, граф, сканер, brief, реестр проектов (`~/.lore/registry.toml`)
- `crates/lorebard-cli` — CLI, MCP-сервер, HTTP API (axum) + встроенный UI (rust-embed)
- `web/` — React + Vite + React Flow; `npm run dev` проксирует `/api` на запущенный `lore serve`
