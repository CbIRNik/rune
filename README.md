# RUNE

**Децентрализованный E2EE-мессенджер нового поколения — аналог Discord без центральных серверов, почты и трекинга.**

Написан на **Rust** (крипто-ядро, локальный демон, P2P-транспорт `iroh`, self-hosted нода и нативный десктоп) и **React + TypeScript + WebGL2** (минималистичный `#000000` интерфейс с персональными 3D-кристаллами рун).

[![Release](https://img.shields.io/github/v/release/CbIRNik/rune?style=flat-square&color=c9a96a)](https://github.com/CbIRNik/rune/releases)
[![License](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-1a1a1a?style=flat-square)](Cargo.toml)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20%7C%20Windows%20%7C%20Universal-1a1a1a?style=flat-square)](#установка-и-релизы)

---

## Ключевые возможности

- **Анонимные аккаунты на сид-фразе («Перворуна»)** — никакой почты, телефонов и OAuth. Идентичность выводится детерминированно из BIP-39 фразы (12/24 слова) в ключ Ed25519 + X25519, а каждое устройство получает отдельную подписанную **Руну устройства** с возможностью мгновенного отзыва.
- **4 уровня приватности чатов** — `Обычный (Common)` с синхронизацией через зашифрованные узлы, `Теневой (Shadow)` напрямую P2P без хранения на серверах, `Секретный (Secret)` с отдельным локальным паролем и антишпион-размытием, и `Эфемерный (Super Secret)` строго в оперативной памяти без записи на диск с мгновенным сжиганием. Приватность существующего чата можно только понизить, но никогда нельзя незаметно повысить.
- **Гильдии и групповые чаты с OpenMLS (RFC 9420)** — сквозное групповое шифрование, подписанный граф конфигурации `GuildConfig` с ролями/правами, заявки на вступление (`Knock`), открытый каталог (`Explore`), авто-фейловер и бесшовная миграция гильдии на другую ноду.
- **Локальная защита устройства** — `Argon2id` + `ChaCha20-Poly1305` (SQLite `WAL + FULL`), скрытые профили, экстренный пароль (`Duress password`) с выборочной очисткой слоёв, зашифрованный сейф соцграфа (`Vault`) и экспорт `.rune-profile`.
- **P2P + Self-Hosted из коробки** — прямой QUIC-обмен через `iroh` и встроенная локальная `rune-node` внутри десктопного приложения: можно создавать гильдии, каналы и чаты сразу после первого запуска, а также подключать свои или публичные ноды по ссылкам `rune://node/...`.
- **Персональные 3D-кристаллы и рунические QR-коды** — для каждого аккаунта и контакта процедурно генерируется уникальный 3D-кристалл (`WebGL2`) и скруглённый QR-код со встроенной руной.
- **Голосовые каналы и стриминг экрана** — адаптивные пресеты звука (`LowSurvival`..`UltraMusic`), перенос звонка между устройствами и захват экрана с выбором разрешения/FPS и превью-режимом.
- **Два языка (RU / EN)** — мгновенное переключение в интерфейсе.

---

## Установка и релизы

Скачайте готовую сборку со страницы [**GitHub Releases**](https://github.com/CbIRNik/rune/releases/latest):

| Платформа | Файл релиза | Описание |
| --- | --- | --- |
| **macOS (Universal — Apple Silicon + Intel)** | `Rune-<ver>-macos-universal.dmg` | Единый `.dmg` для Mac на M1/M2/M3/M4 и Intel |
| **macOS (Apple Silicon)** | `Rune-<ver>-macos-arm64.dmg` | Нативный `.dmg` только для ARM64 (`M1–M4`) |
| **macOS (Intel)** | `Rune-<ver>-macos-x86_64.dmg` | Нативный `.dmg` для Intel Mac (`x86_64`) |
| **Linux (Debian / Ubuntu)** | `Rune-<ver>-linux-x86_64.deb` | Системный пакет с ярлыком и иконкой |
| **Linux (Portable)** | `Rune-<ver>-linux-x86_64.tar.gz` | Портативный архив (`rune` + `web/` + `run.sh`) |
| **Linux Self-Hosted Node** | `rune-node-<ver>-linux-x86_64.tar.gz` | Лёгкий headless-бинарник `rune-node` для VPS/сервера |
| **Windows (`x86_64`)** | `Rune-<ver>-windows-x86_64.zip` | Портативный десктоп `rune.exe` + `rune-daemon.exe` + `rune-node.exe` |
| **Универсальный (любая ОС / Web)** | `Rune-<ver>-universal.tar.gz` / `.zip` | Кроссплатформенный Web-клиент + `serve-web.mjs` для работы с любым `rune-daemon` |

### macOS
1. Откройте `.dmg` и перетащите **Rune.app** в папку `Applications`.
2. При первом запуске (сборка подписана ad-hoc без Apple Developer ID) откройте через **ПКМ → Открыть** или выполните в терминале:
   ```bash
   xattr -dr com.apple.quarantine /Applications/Rune.app
   ```

### Linux (Ubuntu / Debian)
```bash
sudo apt install ./Rune-0.1.11-linux-x86_64.deb
rune
```
Для портативного архива:
```bash
tar -xzf Rune-0.1.11-linux-x86_64.tar.gz
cd Rune-0.1.11-linux-x86_64 && ./run.sh
```
*(На Linux требуются системные библиотеки `libgtk-3-0` и `libwebkit2gtk-4.1-0`.)*

### Windows 10 / 11
1. Распакуйте `Rune-0.1.11-windows-x86_64.zip` в любую папку (например `C:\Rune`).
2. Запустите `rune.exe` (использует встроенный в Windows Microsoft Edge WebView2).

### Android (ARM64 APK — без Google Play)
1. Скачайте `Rune-0.1.11-android-arm64.apk` со страницы [Releases](https://github.com/CbIRNik/rune/releases/latest) и установите на телефон.
2. Приложение содержит встроенный Rust `rune-daemon`, работает без серверов Google и умеет проверять и устанавливать подписанные `.apk`-обновления (`Ed25519 + BLAKE3 + SHA-256`).

### Универсальный релиз (любая ОС и архитектура)
Подходит для запуска на любой платформе (macOS, Linux, Windows, BSD, ARM) в связке с локальным `rune daemon` или `rune-daemon`:
```bash
tar -xzf Rune-0.1.11-universal.tar.gz
cd Rune-0.1.11-universal
node serve-web.mjs
# Откройте http://127.0.0.1:5174 и подключите токен из ipc.token
```

### Проверка контрольных сумм
```bash
shasum -a 256 -c SHA256SUMS.txt
```

---

## Multi-call CLI и Self-Hosted нода

### Установка серверной ноды в 1 команду (Linux VPS)

Скрипт [install-rune-node.sh](scripts/install-rune-node.sh) сам скачает подписанный бинарник `rune-node`, настроит `/etc/rune-node/node.toml`, откроет нужные порты в `ufw` / `firewalld` / `iptables` (не затрагивая существующие правила), поднимет `systemd`-сервис со встроенным **STUN/TURN-релеем** (отдельный `coturn` не нужен) и включит автообновление:

```bash
# Публичная нода (HTTP/WS + iroh QUIC + встроенный STUN/TURN)
curl -fsSL https://raw.githubusercontent.com/CbIRNik/rune/main/scripts/install-rune-node.sh | sudo bash -s -- --public

# Приватная нода (например, в Tailscale или для своей гильдии)
curl -fsSL https://raw.githubusercontent.com/CbIRNik/rune/main/scripts/install-rune-node.sh | sudo bash -s -- --private --owner <RUNE_ID_HEX>
```

Используемые порты ноды (скрипт открывает автоматически, если на сервере включён фаервол):

| Порт | Протокол | Назначение |
| --- | --- | --- |
| `8445` | `TCP` | HTTP/WS API (`node.listen_http`) |
| `3340` | `UDP` | Прямой `iroh` QUIC транспорт (`node.listen_quic`) |
| `3478` | `UDP` | Встроенный STUN/TURN для WebRTC-звонков (`turn.listen_udp`) |
| `49152–50151` | `UDP` | Диапазон медиа-ретрансляции TURN (`turn.min_port..=max_port`) |

### Multi-call CLI

Бинарник `rune` работает в трёх режимах:

```bash
rune                      # Запуск нативного десктопного GUI (+ встроенный rune-daemon)
rune daemon [OPTIONS]     # Запуск локального headless-демона (127.0.0.1 + 0600 Bearer-токен)
rune node init --mode public --data-dir ./node-data
rune node run --config ./node.toml
sudo rune-node update     # Обновление серверной ноды 1 командой (Ed25519 + BLAKE3 + бэкап SQLite)
```

После установки генерируется ссылка `rune://node/...`, которую можно добавить в **Подключённые ноды** (иконка сервера в левой панели) по ссылке или прямому адресу `http://<ip>:8445`. Для автоматического обновления ноды используется `rune-node-update.timer` (или `auto_update = true` в `node.toml`).

---

## Архитектура проекта

Подробная спецификация протокола, криптографии и угроз описана в [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

```text
rune/
├── crates/
│   ├── rune-proto/      # Типы протокола, шифрованные конверты, GuildConfig, GroupConfig, IPC-контракт
│   ├── rune-core/       # BIP-39, Ed25519/X25519, OpenMLS, Argon2id lock, Vault, 4 уровня приватности
│   ├── rune-updater/    # Гибридные автообновления (GitHub + P2P, Ed25519 + BLAKE3 + SHA-256)
│   ├── rune-node/       # Zero-knowledge серверная нода (HTTP/WS + iroh QUIC + SQLite + RAM-only relay)
│   └── rune-daemon/     # Локальный E2EE/P2P демон, зашифрованная SQLite, защищённый loopback IPC
├── apps/
│   ├── web/             # Продакшен-фронтенд (Vite + React + TypeScript + WebGL2 3D rune-gen)
│   └── desktop/         # Нативное multi-call приложение (tao + wry + встроенный rune-daemon)
├── packaging/
│   ├── macos/           # Info.plist, генератор иконок (.icns/.png/.ico), build-dmg.sh
│   ├── linux/           # rune.desktop, сборщик .tar.gz и .deb (build-linux.sh)
│   ├── windows/         # rune.ico, сборщик portable .zip (build-windows.ps1)
│   └── universal/       # Сборщик кроссплатформенного universal-архива (build-universal.sh)
└── docs/
    ├── ARCHITECTURE.md  # Архитектурная спецификация
    └── BACKEND_PLAN.md  # План реализации бэкенда
```

---

## Сборка из исходников и разработка

### Требования
- **Rust** (`stable`, edition 2024 — `>= 1.85`)
- **Node.js** (`>= 20`) + `npm`
- На Linux дополнительно: `libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev libxdo-dev pkg-config`

### Тесты и проверка
```bash
# Все Rust-тесты (крипто-ядро, нода, демон, WebSocket IPC, E2EE-цикл)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Сборка фронтенда
npm --prefix apps/web ci
npm --prefix apps/web run build
```

### Локальный запуск для разработки
```bash
# 1. Запустить фронтенд (добавьте ?demo=1 для автономного UI-макета без демона)
npm --prefix apps/web run dev

# 2. Или запустить нативное desktop-приложение напрямую
cargo run --release -p rune-desktop
```

### Локальная сборка пакетов
```bash
./packaging/macos/build-dmg.sh          # macOS .dmg
./packaging/linux/build-linux.sh        # Linux .deb + .tar.gz + rune-node
./packaging/universal/build-universal.sh # Универсальный Web-релиз
# На Windows (PowerShell):
.\packaging\windows\build-windows.ps1   # Windows portable .zip
```

---

## Модель безопасности

- Серверная нода (`rune-node`) видит только зашифрованные конверты, публичные ключи и подписанные конфиги — содержимое сообщений, вложений и приватных гильдий защищено E2EE (OpenMLS / ChaCha20-Poly1305).
- Локальный IPC-мост (`rune-daemon`) слушает исключительно `127.0.0.1` (или `0600` Unix Domain Socket), требует 32-байтный Bearer-токен с правами `0600` и проверяет строгий allowlist `Origin` + `Host` (защита от CSWSH и DNS Rebinding).
- Сообщения уровня `Super Secret` никогда не записываются на диск и обнуляются в памяти (`zeroize`) при закрытии чата или блокировке профиля.

## Лицензия

Двойная лицензия **MIT** или **Apache-2.0** на выбор пользователя.
