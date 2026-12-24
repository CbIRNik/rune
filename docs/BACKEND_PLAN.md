# Rune — Пошаговый план разработки бэкенда (Фаза 1)

> Область: только бэкенд (`rune-node` + `rune-daemon`), фронтенд (`apps/web`) на этом этапе не трогаем.  
> Процесс для **каждого шага**: реализация модуля → тесты + `clippy -D warnings` → проверка соответствия [ARCHITECTURE.md](ARCHITECTURE.md) → ревью на баги и уязвимости (исправление всех находок до перехода к следующему шагу).

---

## Шаг 1 — `rune-node`: Конфигурация (`node.toml`), ключи, CLI (`init`/`run`) и Storage-слой (SQLite + `blobs/`)
- **Статус:** Выполнен (тесты + clippy + проверка архитектуры + security-ревью пройдены)
- **Модули:** `crates/rune-node/src/{config.rs, keys.rs, storage.rs, blobs.rs, cli.rs, error.rs, lib.rs, main.rs}`
- **Состав работ:**
  - Генерация/загрузка `NodeKey` (Ed25519) в `<data_dir>/node.key` с правами `0600` (на Unix).
  - Конфигурация `node.toml`: `owners`, `mirror_to`, `mirror_releases`, глобальные лимиты (`max_disk_bytes`, `max_memory_mb`, `max_connections`, `max_relay_bandwidth_mbps`), `[relay]` (`off|private|public`), `[storage]` (`off|private|invite_only|public`, `allow_public_vaults`, `max_vault_size_kb`, `public_vault_ttl_days`, `max_guilds`, `max_inline_event_kb`, `max_stored_blob_bytes`, `max_guild_messages_mb`, `max_guild_blobs_mb`, `blob_ttl_days`, `pow_difficulty`).
  - CLI `rune-node init` (интерактивный и неинтерактивный через флаги) → генерирует `node.toml`, `node.key`, печатает `rune://node/...`.
  - Слой SQLite (`sqlx`, `PRAGMA journal_mode = WAL`, `PRAGMA synchronous = FULL`, `PRAGMA foreign_keys = ON`) со всеми таблицами из раздела 12 `ARCHITECTURE.md`: `guild_configs`, `envelopes`, `history_segments`, `mls_group_info`, `key_packages`, `blobs`, `mailboxes`, `vaults`, `account_tombstones`, `gossip_listings`.
  - Файловое хранилище `blobs/<prefix>/<blob_id>`: атомарная запись (`tmp` + `sync_all` + `rename`), строгая проверка `blake3(ciphertext) == blob_id`, учёт квот (`max_stored_blob_bytes`, `max_guild_blobs_mb`, `max_disk_bytes`), вытеснение старых медиа по TTL/FIFO без потери текста, онлайн-снимки БД `VACUUM INTO`.
- **Критерии проверки и ревью:**
  - Unit/интеграционные тесты на конфиг, CLI init, CRUD всех таблиц, атомарность `blobs`, проверку квот, FIFO-вытеснение и `VACUUM INTO`.
  - Security-ревью: path traversal через `blob_id`, права `0600` на `node.key`, DoS/переполнение диска, целостность `blake3`, crash-safety (`WAL + FULL`), отсутствие SQLi.

---

## Шаг 2 — `rune-node`: Слепой Delivery Service (бизнес-логика + валидация) и HTTP/WS API (`axum`)
- **Статус:** Выполнен (тесты + clippy + проверка архитектуры + security-ревью пройдены)
- **Модули:** `crates/rune-node/src/{service.rs, api.rs, ws.rs}`
- **Состав работ:**
  - Доменная служба `NodeService`: проверка доступа на приватной ноде (`owners` + `NodeAccessTicket`), валидация `GuildConfig` (генезис и цепочка `verify_guild_config_transition`), приём и строгая последовательная нумерация `envelopes` (`seq`, `prev_hash`), проверка `AccountTombstone` (блокировка удалённых `RuneId` + очистка их `vault`/`mailbox`), проверка `EnvelopeDelete` (автор / `DELETE_ANY` → физическое удаление шифротекста + `Tombstone`), `KeyPackages` / `GroupInfo`, `blobs` upload/download, `mailboxes`, `vaults` (проверка подписи + монотонной `version` + квот).
  - HTTP/WS API на `axum`: REST эндпоинты для всех операций, WebSocket-подписка на события гильдии и личного Mailbox в реальном времени, веб-страница `/join/...` для инвайтов, `/info` (квоты, лимиты, `max_stored_blob_bytes`) и `/health`.
- **Критерии проверки и ревью:**
  - Интеграционные тесты против живого `axum` сервера (нормальные флоу + негативные security-сценарии: подделка `GuildConfig`, удаление чужого сообщения, загрузка файла сверх лимита, откат версии `vault`, запрос к приватной ноде без тикета).
  - Security-ревью: `DefaultBodyLimit` против OOM DoS, гонки на `seq` (транзакционность), блокировка `AccountTombstone` на всех эндпоинтах, отсутствие XSS в `/join/...`.

---

## Шаг 3 — `rune-node`: P2P-транспорт `iroh` (QUIC endpoint без n0-релеев + mDNS + `iroh-blobs`)
- **Статус:** Выполнен (тесты + clippy + проверка архитектуры + security-ревью пройдены)
- **Модули:** `crates/rune-node/src/p2p.rs`
- **Состав работ:**
  - Запуск `iroh::Endpoint` с `NodeKey` ноды (без дефолтных серверов n0 по умолчанию, настраиваемые релеи и опциональный mDNS).
  - Собственный ALPN протокол `/rune/node/1` для прямых QUIC-соединений от `rune-daemon` (проксирует те же проверенные операции `NodeService`).
  - Поддержка `iroh-blobs` для P2P-раздачи зашифрованных файлов и релизных артефактов.
- **Критерии проверки и ревью:**
  - Тест локального соединения между двумя `iroh` эндпоинтами без интернета и без серверов n0 (передача конверта и зашифрованного блоба).
  - Security-ревью: лимиты числа соединений на `PeerId`, таймауты и лимиты фреймов на QUIC-потоках, проверка доступа на приватной ноде.

---

## Шаг 4 — `rune-daemon`: Профили, Локальный замок (`Argon2id` → DEK), SQLite, Outbox и `Duress`/`Wipe`
- **Статус:** Выполнен (тесты + clippy + проверка архитектуры + security-ревью пройдены)
- **Модули:** `crates/rune-daemon/src/{config.rs, storage.rs, profile.rs, outbox.rs, secret_layer.rs, error.rs}`
- **Состав работ:**
  - Мульти-аккаунт (обычные и «скрытые» профили), создание аккаунта (ник + локальный пароль → Перворуна + 1-я Руна устройства), восстановление по seed и импорт `.rune-profile`.
  - Локальный замок (`DeviceLockRecord`): `unlock`, мгновенная `change_password`, обработка `DuressTriggered` и `MaxAttemptsWipe` с реальным стиранием выбранных категорий (`Common`/`Shadow`/`Secret`) и `VACUUM`.
  - Шифрование локальных секретов в SQLite через `DEK`; изолированная таблица `secret_messages` (ключ `Argon2id` только в RAM); RAM-only `SuperSecretSessionBuffer` (`zeroize`).
  - Offline-first `outbox` с Forward-Encrypted Sealed Box для `Shadow`/`Secret` и локальный кэш `cached_envelopes`.
  - Автоматический self-wipe профиля при верификации `AccountTombstone` своего `RuneId`.
- **Критерии проверки и ревью:**
  - Тесты всех сценариев профилей, смены пароля, скрытого аккаунта, `Duress`, `MaxAttemptsWipe`, усиленного Outbox и отложенного `AccountTombstone` self-wipe.
  - Security-ревью: отсутствие паролей и `SecretLayerKey` на диске/в логах, `0600` права файлов, гарантия что `SuperSecret` никогда не попадает в SQLite.

---

## Шаг 5 — `rune-daemon`: Сетевой движок (`iroh` + `rune-node` клиент + OpenMLS + Гильдии + 4 уровня ЛС)
- **Статус:** Выполнен (тесты + clippy + проверка архитектуры + security-ревью пройдены)
- **Модули:** `crates/rune-daemon/src/{node_client.rs, p2p.rs, engine.rs, storage.rs, profile.rs}` + `tests/daemon_e2e_tests.rs`
- **Состав работ:**
  - Реализация `rune_core::traits::Transport` и `Storage` для нативного демона.
  - Полный цикл гильдий: создание, `GuildConfig` (роли, каналы, баны), инвайт-руны `rune://guild/...`, MLS `Welcome` + `External Commit`, отправка/редактирование/удаление сообщений, загрузка E2EE-файлов с проверкой `max_stored_blob_bytes` (P2P-only / ручной выбор ноды / автовыбор).
  - Полный цикл 4 уровней ЛС (`Common` через Mailbox, `Shadow`/`Secret` напрямую P2P по `iroh` + Sealed Box Outbox при оффлайне, `SuperSecret` только онлайн в RAM + `BurnSession`).
  - Синхронизация Vault (`Manual` / `Auto` / `AutoAndManual`) и обработка `AccountTombstone` при реконнекте оффлайн-устройств.
- **Критерии проверки и ревью:**
  - Интеграционный тест: 1 `rune-node` + 2 `rune-daemon` (создание аккаунтов, руны, E2EE-гильдия, правка/удаление, обычные и P2P-файлы сверх лимита, все 4 уровня ЛС, проверка SQLite ноды на 0 открытых данных, оффлайн `AccountTombstone` self-wipe).
  - Security-ревью: жёсткое соблюдение `msg_level >= chat_level`, проверка `sender == author` при `MessageEdit`, гарантия что `Shadow`/`Secret`/`SuperSecret` никогда не уходят на ноду.

---

## Шаг 6 — `rune-daemon`: Локальный IPC API (`axum` HTTP/WS + UDS) и финальная E2E-проверка бэкенда
- **Статус:** Выполнен (тесты + clippy + проверка архитектуры + security-ревью пройдены)
- **Модули:** `crates/rune-daemon/src/{ipc.rs, main.rs}` + `tests/daemon_ipc_e2e_tests.rs`
- **Состав работ:**
  - HTTP + WebSocket IPC на `127.0.0.1:<port>` (и Unix Domain Socket на macOS/Linux) с генерацией случайного 32-байтного Bearer-токена в файл с правами `0600` и строгой проверкой `Origin`.
  - Полная маршрутизация `ClientCommand` → `DaemonEngine` → `DaemonEvent` (broadcast по WS), сверка `IPC_PROTOCOL_VERSION`.
  - CLI флаги `--data-dir`, `--ipc-port`, `--bind-uds` для удобного поднятия нескольких локальных инстансов при разработке.
- **Критерии проверки и ревью:**
  - Полный E2E-тест бэкенда через WebSocket IPC (2 демона + 1 нода).
  - Security-ревью IPC: защита от Cross-Site WebSocket Hijacking (CSWSH), DNS rebinding, неавторизованных локальных запросов без Bearer-токена, права `0600` на токен-файл.
