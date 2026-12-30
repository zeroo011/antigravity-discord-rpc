# Antigravity Discord Rich Presence (RPC)

[![CI](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/ci.yml/badge.svg)](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/ci.yml)
[![Release](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/release.yml/badge.svg)](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/release.yml)
[![Platform](https://img.shields.io/badge/Platform-Linux%20%7C%20macOS%20%7C%20Windows-blue.svg)](https://github.com/zeroo011/antigravity-discord-rpc/releases)
[![Rust](https://img.shields.io/badge/Written%20in-Rust-orange.svg)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

Быстрая и приватная интеграция **Discord Rich Presence (RPC)** для **Google Antigravity** (Desktop, IDE и CLI).  
Переписано на **Rust**: один компактный бинарник без Python и внешних зависимостей — хуки отрабатывают за ~1 мс, а демон занимает ~2 МБ RAM.

---

## Возможности

- **Удобная CLI-установка в одну команду**: автоматически прописывает хуки Antigravity, создаёт `config.toml` и настраивает автозапуск (`systemd` на Linux, `launchd` на macOS, автозагрузка на Windows).
- **Гибкие настройки приватности** (с мгновенным переключением на лету без перезапуска):
  - `strict` — полностью скрывает тему, файлы, команды и даже тип действия (нейтральный статус *«Работает в Antigravity»*).
  - `balanced` *(по умолчанию)* — показывает только категорию работы (*«Вайбкодит»*, *«Редактирует код»*, *«Запускает команду»*, *«Анализирует проект»*, *«Тестирует в браузере»*), но **скрывает** имена файлов, описания команд, роли субагентов и тему задачи.
  - `detailed` — показывает короткие имена файлов и очищенные команды, автоматически маскируя токены/пароли/SSH-хосты и уважая `ignore_paths` (`.env*`, `*secret*`, `*.key` и т.д.).
- **Пауза / инкогнито**: `antigravity-rpc pause 1h` очищает статус на час и сам возвращает его обратно.
- **Умный демон**:
  - Дебаунс и дедупликация обновлений (без спама в Discord IPC).
  - Игнорирует внутренние служебные инструменты Antigravity (`update_focus`, `update_steps` и т.п.).
  - Поддержка нативного Discord, **Flatpak Discord**, **Snap Discord**, **Vesktop** и **ArmCord** на Linux, плюс macOS и Windows Named Pipes.
  - Автоматически очищает статус при закрытии Antigravity и корректно обрабатывает выход ПК из сна.
  - Hot-reload конфига (`config.toml`) без перезапуска демона.
- **Локализация и брендинг**: встроенные языки `ru` / `en`, кастомные тексты, режимы таймера (`session` / `task` / `off`), настраиваемый `client_id`, иконки и RPC-кнопки.

---

## Быстрая установка

### Linux / macOS

```bash
curl -fsSL https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.sh | bash
```

С передачей параметров сразу при установке (например, максимальная приватность и английский язык):

```bash
curl -fsSL https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.sh | bash -s -- --privacy strict --lang en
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
# Проверить состояние демона, Discord IPC и приватности
antigravity-rpc status
antigravity-rpc doctor

# Переключить приватность на лету (мгновенно обновляет статус)
antigravity-rpc privacy strict     # ничего не палить
antigravity-rpc privacy balanced   # только тип действия (по умолчанию)
antigravity-rpc privacy detailed   # с файлами и санитизированными командами

# Временно скрыть статус (режим инкогнито)
antigravity-rpc pause              # до ручного resume
antigravity-rpc pause 1h30m        # на 1.5 часа
antigravity-rpc resume

# Управление конфигом (демон подхватывает изменения автоматически)
antigravity-rpc config show
antigravity-rpc config path
antigravity-rpc config set lang en
antigravity-rpc config set timer task          # session | task | off
antigravity-rpc config set show-model true     # true | false | auto
antigravity-rpc config ignore-add "~/work/*"   # всегда скрывать файлы из этой папки

# Удаление сервиса и хуков (другие хуки в hooks.json не затрагиваются)
antigravity-rpc uninstall
antigravity-rpc uninstall --purge              # также удалить config.toml
```

---

## Своё приложение Discord (брендинг и иконки)

По умолчанию используется публичный fallback `client_id` (поэтому Discord может показывать название стороннего приложения). Чтобы в профиле отображалось **Antigravity** с вашим логотипом и иконками, выполните:

```bash
antigravity-rpc app-setup
```

Команда выведет пошаговую инструкцию. После создания приложения в [Discord Developer Portal](https://discord.com/developers/applications) примените свой ID одной командой:

```bash
antigravity-rpc config set client-id YOUR_APPLICATION_ID
antigravity-rpc config set large-image antigravity_logo
antigravity-rpc config set large-text "Google Antigravity"
```

> Также поддерживаются прямые HTTPS-ссылки на изображения в `large_image` и до 2 кнопок через `antigravity-rpc config button-add "Label" "https://..."`.

---

## Уровни приватности

| Режим | Что видно в Discord | Имена файлов | Команды / `toolSummary` | Тема задачи |
| :--- | :--- | :---: | :---: | :---: |
| `strict` | Только нейтральный статус (*«Работает в Antigravity»*) | Нет | Нет | Нет |
| `balanced` *(default)* | Категория действия (*«Редактирует код»*, *«Запускает команду»*...) | Нет | Нет | Нет |
| `detailed` | Категория + имя файла (без пути) / очищенная команда | Да* | Да* | Ограниченно |

*\*Файлы и пути, совпадающие с `privacy.ignore_paths` (`.env*`, `*secret*`, `*.key` и т.д.), всегда скрываются даже в режиме `detailed`.*

Пример полной конфигурации: [config.example.toml](config.example.toml).

---

## Архитектура

```text
Google Antigravity (Hooks: SessionStart / PreInvocation / PreToolUse / Stop)
          │
          ▼ (~1 мс, быстрый путь в Rust)
antigravity-rpc hook   ──► фильтрация служебных тулов + приватность
          │
          ▼ Local IPC (Unix Socket 0600 / 127.0.0.1:39184)
antigravity-rpc daemon ──► дебаунс, hot-reload config.toml, мониторинг процесса
          │
          ▼ Discord IPC (native / Flatpak / Snap / Vesktop / Windows Named Pipe)
Discord Desktop
```

---

## Разработка и тесты

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

Тег вида `v2.0.0` автоматически запускает GitHub Actions (`.github/workflows/release.yml`), собирая бинарники под Linux (`x86_64`, `aarch64`), macOS (`arm64`, `x86_64`) и Windows (`x86_64`) с `SHA256SUMS.txt`.

---

## Лицензия

[MIT](LICENSE)
