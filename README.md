<p align="center"><img src="docs/bard.svg" width="140" alt="Lore Bard"></p>

<h1 align="center">Lore Bard</h1>

> Бард, который помнит сагу твоего проекта и пересказывает её каждому новому агенту.
> CLI: `lore` (`lore tell` — то же, что `lore brief`).

**Lore Bard — память проекта для AI-агентов.** Приложение обычно живёт в нескольких репозиториях
(back, front, admin…), а агент видит только тот, в котором запущен, и каждый раз начинает с нуля.
Lore Bard держит отдельный **context-репозиторий** (markdown + git) с картой модулей всех реп, их
зависимостями и логом каждого изменения: что попросили, почему, что ответили и что поменяли.
Claude Code и Codex читают его в начале задачи и сами дописывают в конце — через CLI, skill или MCP.

Всё работает локально и офлайн: никаких серверов, облачных API и скачивания моделей.
Синхронизация между компами — обычный `git push` / `pull` context-репы.

## Установка

Нужны Rust stable, Node.js 20+ и git.

```sh
cd web && npm ci && npm run build && cd ..   # UI встраивается в бинарник при компиляции
cargo install --path crates/lorebard-cli     # → `lore` в PATH
```

Готовые бинарники (linux x86_64, windows x86_64, macOS arm64/x86_64) прикладываются к GitHub Releases.

> **Windows Smart App Control** иногда блокирует свежесобранные build-скрипты и тестовые exe
> (`os error 4551`, «Политика управления приложениями заблокировала этот файл», или
> `can't find crate for clap_derive`). Лечится `cargo clean -p <crate>` и повторной сборкой.
> Первый запуск нового exe из bash может ответить `Permission denied` — повторите ещё раз.

## Быстрый старт

```sh
lore init shop-context --description "Интернет-магазин"
cd shop-context
lore repo add back  --path ../shop-back      # url и стек определятся сами
lore repo add front --path ../shop-front
lore scan              # находит модули: Cargo/npm workspaces с зависимостями или папки src/*
lore serve --open      # граф модулей в браузере
lore install           # skill для Claude Code + секция в ~/.codex/AGENTS.md
git remote add origin … && lore sync
```

На другом компе:

```sh
lore clone git@github.com:me/shop-context.git
lore -p shop repo path back ~/code/shop-back
```

Дальше `lore` сам понимает проект по текущей папке — в том числе изнутри любой привязанной code-репы.
Порядок выбора проекта: `--project` / `LORE_PROJECT` (имя из реестра или путь) → `LORE_ROOT` →
`lore.toml` выше по дереву → зарегистрированный проект, чья репа содержит текущую папку.

## Context-репозиторий

```
shop-context/                  ← отдельный git-репозиторий
├── lore.toml                  ← проект + список code-реп (имя, url, стек, описание)
├── modules/back/auth.md       ← doc модуля: YAML-frontmatter (summary, paths, depends_on, tags) + markdown
├── log/2026/10/2026-10-29-1155-fix-login-redirect-loop.md
│                              ← одна запись = одно изменение: ## Request / Reason / Response / Changes / Notes
├── decisions/                 ← длинные архитектурные заметки
├── AGENTS.md, README.md
└── .lore/local.toml           ← пути к чекаутам реп на ЭТОМ компе (в .gitignore)
```

Id модуля — `<repo>/<name>` (например `back/auth`, `front/pages/settings`); `depends_on` может
указывать на модули других реп. Реестр известных на машине проектов — `~/.lore/registry.toml`
(переопределяется через `LORE_HOME`: тогда `<LORE_HOME>/registry.toml`).

## Команды

| Команда | Что делает |
|---|---|
| `lore init [dir] [--name] [--description]` | создать context-репу (git init + регистрация) |
| `lore clone <url> [dir]` | склонировать context-репу и зарегистрировать её |
| `lore projects` / `lore root` | известные на этом компе проекты / какой выбран сейчас |
| `lore repo add <name> [--path] [--url] [--stack] [--description]` | добавить или обновить code-репу |
| `lore repo path <name> <dir>` / `lore repo list` | привязать чекаут на этом компе / список реп |
| `lore scan [repo] [--dry-run]` | найти модули в репах и создать заготовки docs для новых; у папок-модулей связи берутся из `import` (TS/JS, Python) и дописываются в docs, где `depends_on` ещё пуст |
| `lore module list / show <id> / path <id>` | список модулей, doc + история, путь к файлу |
| `lore module set <id> [--title] [--summary] [--paths] [--depends-on] [--tags] [--body-file]` | создать или обновить doc; не указанные поля не меняются, `--depends-on ""` очищает |
| `lore log --kind fix --title … -m back/auth --request … --reason … --response … --changes …` | записать изменение; `--date` — записать задним числом, `--stdin` / `--body-file` для длинного текста |
| `lore changes [-m id] [-n 20]` | лента изменений (по модулю — включая подмодули) |
| `lore brief [-m id,…] [--recent 15]` (`lore tell`) | ввод в курс дела: репы, карта модулей, последние изменения, фокус-модули с историей |
| `lore tell --for "<задача>" [--budget 4000]` | контекст под задачу: релевантные модули целиком + соседи, нужные записи лога, в пределах бюджета токенов |
| `lore brief --files <пути>` / `lore which <путь>…` | контекст для файлов / какой модуль владеет файлом |
| `lore search <слова>` | ранжированный поиск (BM25, ru/en стемминг, опечатки) по докам и логу |
| `lore graph [--json]` | граф зависимостей модулей |
| `lore serve [--port 7420] [--open] [--all] [--sync <мин>]` | web UI; `--all` — все проекты из реестра, `--sync` — авто-`git pull` раз в N минут (никогда не коммитит и не пушит) |
| `lore mcp` | MCP-сервер по stdio |
| `lore sync [-m msg]` | commit + pull --rebase + push context-репы |
| `lore sync --on-log on\|off [--local]` | авто-синк после записи: при `on` каждая запись (`lore log`, MCP `lore_log_change`) сразу коммитит и пушит context-репу. По умолчанию выключено. Настройка лежит в `lore.toml` (`[sync] on_log = true`, для всех машин проекта); `--local` пишет её в `.lore/local.toml` только для этой машины и перекрывает `lore.toml`. Неудачный push не роняет команду: запись остаётся (закоммиченной локально), причина печатается, поделиться можно позже через `lore sync` |
| `lore ingest [repo] [--since дата_или_sha] [--dry-run]` | новые коммиты code-реп → черновики записей (`draft,ingested`); маркер в `.lore-state/ingest.toml` (коммитится) |
| `lore stale [--json]` | модули, чей код менялся после обновления их doc (`updated:` во frontmatter) |
| `lore refresh [модуль] [-n 3]` | для устаревших модулей печатает текущий doc, коммиты и ограниченный diff с даты `updated` и инструкцию агенту: предложить правку и записать её через `lore module set` только после согласия человека; сам lore ничего не пишет и не вызывает LLM или сеть |
| `lore impact [--staged] [--base <ref>] [пути…] [-n 15] [--json]` | что задевает изменение (по умолчанию рабочее дерево git-репы в текущей папке): модули, зависимые модули через репы (ближние первыми), записи лога и прошлые фиксы, устаревшие docs, открытые риски. Пути без флагов считаются изменёнными, с `--staged` / `--base` — сужают diff |
| `lore risk list [-m модуль] [--severity x] [--status x] [--json]` / `show <id>` / `add …` / `set <id> --status fixed` | риски — проверенные проблемы в коде, `risks/<id>.md` (severity: critical\|high\|medium\|low, status: open\|fixed\|wontfix); открытые риски модулей попадают в начало `lore brief` / `tell` |
| `lore dead [-m модуль] [--json]` | мёртвый код в JS/TS- и Python-репах: файлы, недостижимые по импортам от точек входа, экспорты и верхнеуровневые `def`/`class`, которые никто не импортирует, и npm-зависимости без использования; динамическую загрузку Python не прослеживает и называет такие места в выводе |
| `lore usage [--days N] [--home каталог] [--json]` | токены сессий Claude Code с lore и без него по локальным транскриптам (только чтение, без сети; `LORE_CLAUDE_HOME` вместо `--home`). Группы не рандомизированы; процент выводится только при 20+ сессиях в каждой группе |
| `lore api [--unused] [--unmatched] [--json] [-m модуль] [--write]` | HTTP-связи между репами, которых не видно по импортам: вызовы axios/fetch сопоставляются с роутами NestJS; показывает эндпоинты без клиентов и вызовы в никуда, `--write` дописывает связи в `depends_on` клиентских модулей |
| `lore doctor [--json]` | проверка базы: битый frontmatter, неизвестные модули, висячие `depends_on`, дубли коммитов…; exit 1 при ошибках |
| `lore install [--claude] [--codex] [--hooks]` | поставить интеграции для агентов; `--hooks` — хуки Claude Code (Stop, SessionStart, UserPromptSubmit, PreToolUse, SubagentStart) |
| `lore hook stop` | вызывается хуком: если в репе есть незаписанная работа, просит агента сделать `lore log`; если сессия работала с модулем без описания (его нет в базе — случай «no docs yet» — или doc остался пустой заготовкой), просит описать его через `lore module set` / `lore_upsert_module` — один раз за сессию на модуль, не больше трёх за остановку |
| `lore hook session-start` | вызывается хуком: короткий контекст сессии (проект, репы, как получить контекст задачи, обязанность логировать, открытые critical-риски), до ~500 токенов; при любой проблеме молчит и завершается с кодом 0 |
| `lore hook user-prompt` | вызывается хуком на каждый запрос пользователя: тем же сопоставлением, что и `lore tell --for`, находит модули запроса и добавляет короткий бриф (описание, открытые риски, прошлые изменения), до ~600 токенов. Молчит, если запрос пустяковый, ничего толком не совпало или модуль в этой сессии уже показан (состояние — в `~/.lore/sessions/`, не в context-репе) |
| `lore hook pre-tool-use` | вызывается хуком перед `Edit` / `Write` / `MultiEdit` / `NotebookEdit`: при первой за сессию правке файла модуля добавляет его описание, открытые риски и последние изменения. Только контекст — решения о разрешении не выносит, правку не блокирует и не задерживает. На вызове `Agent` ничего не выводит, а запоминает задачу субагента для `subagent-start` |
| `lore hook subagent-start` | вызывается хуком при старте субагента: та же карта проекта, что у сессии (вместо обязанности логировать — просьба отчитаться родителю), плюс бриф по задаче субагента. Событие SubagentStart задачу не передаёт, поэтому бриф строится по промпту вызова `Agent`, который запомнил `pre-tool-use`; одновременно запущенные субагенты одного типа сопоставляются по порядку |

Виды записей: `fix`, `feature`, `refactor`, `decision`, `incident`, `note`.

## Веб-интерфейс

`lore serve --open` — всё в браузере, локально на `127.0.0.1`:

- **Граф** модулей по репам: тачпад — два пальца двигают, щипок зумит; узлы и целые репы можно перетаскивать.
  У выбранного модуля связи окрашены по направлению (что он использует / кто использует его), есть карточка
  связей и режим «только связи модуля» (двойной клик или `N`). Метки: «устарел», недавние изменения.
  **Таймлайн** внизу подсвечивает модули, менявшиеся в выбранный период, и умеет проигрывать историю по неделям.
- **Лента** изменений с фильтром по видам; записи и модули **редактируются прямо в браузере**
  (markdown с превью), ссылки на коммиты ведут на GitHub/GitLab.
- **Статистика**: самые «болезненные» модули (fix + incident), активность по неделям, авторы и агенты.
- **Мёртвый код**: неиспользуемые файлы и экспорты по модулям, каждый открывается в VS Code; на графе кнопка «☠ Мёртвый код»
  подсвечивает модули с находками, а карточка модуля показывает, что именно в нём не используется.
- **Риски**: проверенные проблемы по серьёзности и модулям, смена статуса, ссылки в VS Code; на графе — значок ⚠ у модулей
  с открытыми рисками, а карточка модуля их перечисляет.
- **Сага для агента**: тот же brief, что и `lore tell`, — скопировать и вставить любому агенту.
- Переключатель проектов (`--all`), индикатор git-синхронизации, светлая / тёмная тема.

## Интеграция с агентами

**Claude Code.** `lore install --claude` кладёт skill в `~/.claude/skills/lore/SKILL.md`: агент
сам вызывает `lore tell --for "<задача>"` в начале задачи и `lore log` после каждого изменения.
`lore install --hooks` добавляет хуки — lore сам приносит контекст, не дожидаясь, пока агент его попросит:
SessionStart даёт каждой сессии короткую карту проекта, даже если агент не открыл skill; UserPromptSubmit
к каждому запросу добавляет бриф по модулям, которых он касается; PreToolUse перед первой правкой модуля
напоминает его описание и открытые риски (и то и другое — один раз за сессию на модуль); SubagentStart
отдаёт карту проекта и бриф по задаче субагентам, которые стартуют с пустым контекстом;
Stop возвращает агента записать лог, если работа не записана, и один раз просит описать модуль,
с которым сессия работала, а описания у него ещё нет. MCP по желанию:

```sh
claude mcp add lore --scope user -- lore mcp
```

**Codex.** `lore install --codex` дописывает секцию в `~/.codex/AGENTS.md`. MCP — в `~/.codex/config.toml`:

```toml
[mcp_servers.lore]
command = "lore"
args = ["mcp"]
```

MCP-инструменты: `lore_brief` (с `task` / `files` / `budget`), `lore_which`, `lore_list_modules`,
`lore_get_module`, `lore_search`, `lore_recent_changes`, `lore_log_change`, `lore_upsert_module`,
`lore_doctor`, `lore_stale`, `lore_dead`, `lore_impact`, `lore_refresh`, `lore_api`, `lore_risks`. Имя агента в записях берётся из
`--agent` или `LORE_AGENT`, автор — из `git config user.name` context-репы.

## Разработка

```
crates/lorebard-core   модель, frontmatter, workspace, граф, сканер, brief, поиск (BM25), focus-brief,
                       ingest, stale, health (doctor), stats, реестр проектов
crates/lorebard-cli    CLI (clap), MCP-сервер, HTTP API (axum) + встроенный UI (rust-embed), хуки, авто-sync
web/                   React + Vite + React Flow; маскот — web/src/Bard.tsx (inline SVG)
```

- UI в режиме разработки: запустите `lore serve` (порт 7420) и `cd web && npm run dev` —
  Vite проксирует `/api` на `http://127.0.0.1:7420`.
- Тесты: `cargo test` (ядро — на временных папках, CLI и MCP — запуском собранного `lore`;
  реестр изолирован через `LORE_HOME`). Перед коммитом: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`.
- CI (`.github/workflows/ci.yml`) гоняет сборку web, fmt, clippy и тесты на Linux, Windows и macOS;
  тег `v*` собирает релизные бинарники (`release.yml`).

Подробнее — в [CONTRIBUTING.md](CONTRIBUTING.md).

## Лицензия

MIT — см. [LICENSE](LICENSE).
