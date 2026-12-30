<div align="center">

# Antigravity Discord Rich Presence (RPC)

**Быстрая и приватная интеграция Discord Rich Presence для Google Antigravity (Desktop, IDE и CLI)**

[![CI](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/ci.yml/badge.svg)](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/ci.yml)
[![Release](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/release.yml/badge.svg)](https://github.com/zeroo011/antigravity-discord-rpc/releases)
[![Platform](https://img.shields.io/badge/Platform-Linux%20%7C%20macOS%20%7C%20Windows-blue.svg)](https://github.com/zeroo011/antigravity-discord-rpc/releases)
[![Rust](https://img.shields.io/badge/Written%20in-Rust-orange.svg)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

[English](README.md) | **Русский**

</div>

---

Показывает статус вашей работы с AI-агентом **Google Antigravity** в профиле Discord — без утечек имён файлов, названий проектов, секретов и темы текущей задачи.

Написано на **Rust**: один автономный бинарник (~1.2 МБ) без Python и внешних зависимостей. Хуки отрабатывают за **~1–2 мс**, а фоновый демон занимает **~3 МБ RAM**.

## Возможности

- **Удобная CLI-установка в одну команду**: автоматически прописывает хуки Antigravity, создаёт `config.toml` и настраивает автозапуск (`systemd` на Linux, `launchd` на macOS, `HKCU\...\Run` на Windows).
- **Приватность из коробки** (мгновенное переключение без перезапуска демона):
  - `strict` — только нейтральный статус (*«Работает в Antigravity»*); скрывает файлы, команды, инструменты и даже тип действия.
  - `balanced` *(по умолчанию)* — показывает только категорию работы (*«Вайбкодит»*, *«Редактирует код»*, *«Запускает команду»*, *«Анализирует проект»*, *«Тестирует в браузере»*), но **полностью скрывает** имена файлов, описания команд, тему задачи и роли субагентов.
  - `detailed` — показывает короткие имена файлов (без пути) и очищенные команды, автоматически маскируя токены, пароли, URL с кредами и SSH-хосты, и уважая `ignore_paths` (`.env*`, `*secret*`, `*.key` и т.д.).
- **Режим инкогнито / пауза**: `antigravity-rpc pause 1h` сразу очищает статус в Discord и сам возвращает его через час.
- **Умный и лёгкий демон**:
  - Дебаунс и дедупликация обновлений (без спама в Discord IPC).
  - Фильтрация внутренних служебных инструментов Antigravity (`update_focus`, `update_steps` и т.п.).
  - Поддержка нативного Discord, **Flatpak Discord**, **Snap Discord**, **Vesktop** и **ArmCord** на Linux, а также macOS и Windows Named Pipes.
  - Автоматически очищает статус при закрытии Antigravity, корректно переживает выход ПК из сна и перезапуск Discord, не допускает запуск дублей демона.
  - Автоматический hot-reload при изменении `config.toml`.
- **Локализация и свой брендинг**: встроенные языки `ru` / `en`, кастомные тексты, режимы таймера (`session` / `task` / `off`), настраиваемый `client_id`, свои иконки (или прямые URL) и до 2 кнопок RPC.

---

## Быстрая установка

### Linux / macOS

```bash
curl -fsSL https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.sh | bash
```

С параметрами сразу при установке (например, максимальная приватность и русский язык):

```bash
curl -fsSL https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.sh | bash -s -- --lang ru --privacy strict
```

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.ps1 | iex
```

### Сборка из исходников (Cargo)

```bash
git clone https://github.com/zeroo011/antigravity-discord-rpc.git
cd antigravity-discord-rpc
./install.sh --from-source
```

---

## Управление через CLI

```bash
# Проверить состояние демона или запустить полную диагностику
antigravity-rpc status
antigravity-rpc doctor

# Переключить приватность на лету (мгновенно обновляет статус)
antigravity-rpc privacy strict      # ничего не палить (нейтральный статус)
antigravity-rpc privacy balanced    # только категория действия (по умолчанию)
antigravity-rpc privacy detailed    # с файлами и санитизированными командами

# Временно скрыть статус (инкогнито)
antigravity-rpc pause               # до ручного resume
antigravity-rpc pause 1h30m         # на 1 час 30 минут
antigravity-rpc resume

# Управление конфигом (живой демон подхватывает изменения сам)
antigravity-rpc config show
antigravity-rpc config path
antigravity-rpc config set lang ru
antigravity-rpc config set timer task            # session | task | off
antigravity-rpc config set idle-timeout 60       # секунд до перехода в Idle
antigravity-rpc config set show-model true       # true | false | auto
antigravity-rpc config ignore-add "~/work/*"     # всегда скрывать файлы из этой папки

# Отправить тестовый статус на 5 секунд для проверки Discord IPC
antigravity-rpc test

# Удаление сервиса и хуков (другие хуки в hooks.json не затрагиваются)
antigravity-rpc uninstall
antigravity-rpc uninstall --purge                # также удалить config.toml
```

---

## Своё приложение Discord (брендинг и иконки)

По умолчанию используется публичный fallback `client_id`, чтобы всё работало сразу (из-за этого Discord может отображать название стороннего приложения). Чтобы в профиле показывалось **Antigravity** с вашим логотипом и иконками, выполните:

```bash
antigravity-rpc app-setup
```

После создания приложения в [Discord Developer Portal](https://discord.com/developers/applications) примените свой Application ID одной командой (демон переподключится сам):

```bash
antigravity-rpc config set client-id YOUR_APPLICATION_ID
antigravity-rpc config set large-image antigravity_logo
antigravity-rpc config set large-text "Google Antigravity"
```

> Подсказка: в `large_image` и маленьких иконках также работают прямые HTTPS-ссылки на картинки, а кнопки добавляются через `antigravity-rpc config button-add "Label" "https://..."` (максимум 2).

---

## Уровни приватности

| Режим | Что видно в Discord | Имена файлов | Команды / `toolSummary` | Тема задачи |
| :--- | :--- | :---: | :---: | :---: |
| `strict` | Только нейтральный статус (*«Работает в Antigravity»*) | Нет | Нет | Нет |
| `balanced` *(default)* | Категория действия (*«Редактирует код»*, *«Запускает команду»*...) | Нет | Нет | Нет |
| `detailed` | Категория + имя файла (без пути) или очищенная команда | Да* | Да* | Ограниченно |

*\*Файлы и пути, совпадающие с `privacy.ignore_paths` (`.env*`, `*secret*`, `*credential*`, `*.pem`, `*.key` и т.д.), всегда скрываются даже в режиме `detailed`.*

Полный пример настроек с гранулярными флагами и кастомными текстами — в [config.example.toml](config.example.toml).

---

## Архитектура

```text
Google Antigravity (Hooks: SessionStart / PreInvocation / PreToolUse / Stop)
          │
          ▼ (~1–2 мс, быстрый путь на Rust, потоковый JSON)
antigravity-rpc hook   ──► фильтрация служебных тулов + приватность
          │
          ▼ Local IPC (приватный Unix Socket 0700/0600 на Linux/macOS; токен-TCP на Windows)
antigravity-rpc daemon ──► дебаунс, дедупликация, hot-reload config.toml, мониторинг процесса
          │
          ▼ Discord IPC (native / Flatpak / Snap / Vesktop / Equibop / Legcord / Named Pipe)
Discord Desktop
```

---

## Разработка

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

Пуш тега вида `v*` запускает [release.yml](.github/workflows/release.yml) и собирает релизные архивы для Linux (`x86_64`, `aarch64`), macOS (`arm64`, `x86_64`) и Windows (`x86_64`) вместе с `SHA256SUMS.txt`.

История изменений — в [CHANGELOG.md](CHANGELOG.md).

## Лицензия

[MIT](LICENSE)
