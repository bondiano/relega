---
title: "Руководство по встраиваемым системам и ESP32"
description: "Сборка и тестирование переносимых акторов, Telegram-ботов, флеш-хранилища и MQTT 5 для ESP32, ESP32-C3 и ESP32-C6."
sidebar:
  label: "Встраиваемые системы и ESP32"
---

`relega-core`, `relega-cluster`, `relega-device`, `relega-room` и минимальный фасад Telegram (`relega` с `default-features = false, features = ["telegram"]`) поддерживают `#![no_std]` и `alloc` без Tokio и десктопных HTTP-клиентов.

<a id="roles"></a>

## 1. Роли владения для встраиваемых устройств

![Роли владения Standalone, Edge и Remote для ESP32 поверх двухслотового FlashStore с CRC32, канонического CBOR и MQTT 5](/relega/diagrams/d2/17-esp32-roles-flash.svg)

Выберите единый источник истины для каждого адреса сущности ещё до выбора транспорта. Не допускайте двух независимых писателей, меняющих один счётчик во время потери связи. Ни одна из этих ролей не требует от микроконтроллера участия в голосовании кластера.

| Роль | Пока нет связи | После переподключения |
| --- | --- | --- |
| **Standalone** | Плата владеет сущностью и обрабатывает локальные команды датчиков или UART в ограниченной памяти | Сервер не нужен; восстановление после потери питания опирается на ограниченную локальную флеш-память (`FlashStore`) |
| **Edge** | Плата владеет локальным состоянием и ставит факты в прошедшем времени в очередь для удалённой проекции; при переполнении outbox новые команды отклоняются до подтверждения | Повторная отправка ожидающих фактов с исходными идентификаторами команд; сервер дедуплицирует их и возвращает прикладные подтверждения |
| **Remote** | Сущностью владеет сервер; плата сохраняет на флеш и ставит в очередь ограниченную ожидающую команду | Повтор того же идентификатора команды и ожидание серверной квитанции до отчёта о фиксации |

Роли Edge и Remote могут уживаться на одной плате для разных адресов (например, плата владеет локальными показаниями датчика, а сервер владеет целевой конфигурацией).

## 2. Переносимая архитектура и ограничения чипов

- **`no_std` + `alloc`:** прошивка инициализирует [глобальный аллокатор](https://docs.espressif.com/projects/rust/book/application-development/alloc.html), настраивает сеть и подключает HTTPS- или MQTT-транспорт.
- **ESP32-C3 (нет атомарных операций над указателями):** целевая платформа `riscv32imc-unknown-none-elf` не поддерживает атомарный CAS, нужный для `Arc`. Роутер Relega автоматически переключается по `target_has_atomic = "ptr"`, клонируя совпавшие обработчики, middleware и гарды напрямую вместо обёртки в `Arc`. Держите замыкания обработчиков компактными и реализующими `Clone`.
- **Классический ESP32 (Xtensa):** размещайте аллокации `Arc` во внутренней RAM из-за [ограничений атомарных операций в PSRAM](https://docs.espressif.com/projects/rust/book/application-development/alloc.html#psram).
- **Ограниченные буферы ответов:** клиент Telegram буферизует тело каждого HTTP-ответа в `Vec<u8>`. Начинайте поллинг с `GetUpdates::new().limit(1)` и задайте явный лимит байтов ответа в вашем `Transport` на плате (включая чанковые ответы без `Content-Length`).

<a id="flash"></a>

## 3. Ограниченное флеш-хранилище и MQTT 5 (`relega-device`)

[`relega-device`](https://github.com/bondiano/relega/blob/main/crates/device/README.md) содержит строительные блоки `#![no_std]` + `alloc` для восстановления после потери питания и связи со шлюзом:

- **Двухслотовый `FlashStore` с CRC32 (`RLFL`):** поочерёдно пишет в неактивный слот флеш-памяти, вычисляет и перечитывает контрольную сумму CRC32 перед увеличением номера поколения, сохраняет предыдущий валидный слот при обрыве питания посреди записи, соблюдает бюджеты размера и числа записей и останавливается по принципу fail-closed с `UnsupportedSchema` или `UnrecoverableCorruption`, а не сбрасывает выданный счётчик.
- **Канонический фрейминг CBOR (`RLCB`, фича `cbor` в `relega-core`):** детерминированное кодирование со строгой проверкой диапазонов целых чисел, ограничениями размера до аллокации и отказом (fail-closed) при неизвестных версиях схемы или отсутствии обязательных полей.
- **Sans-I/O движок MQTT 5.0 QoS 1 (`MqttDeviceClient`, `MqttGatewayReceiver`):** проверяет байтовые лимиты CBOR и MQTT до записи во флеш, соблюдает `TopicAcl` (включая `response_topic`) и жёстко разделяет брокерский `PUBACK` и сквозное прикладное подтверждение (`WireFrame::Ack`). Устройство удерживает ожидающие команды во флеш-памяти через переподключения MQTT и истечение сессии на брокере, пока не придёт прикладное подтверждение для этой команды.

<a id="builds"></a>

## 4. Проверки на хосте и кросс-компиляция

В [CI](https://github.com/bondiano/relega/blob/main/.github/workflows/ci.yml) раздельно проверяются сборки для RISC-V и Xtensa. Короткие команды Cargo определены в [`.cargo/config.toml`](https://github.com/bondiano/relega/blob/main/.cargo/config.toml).

### Тесты на хосте (без железа)

```sh
cargo test --locked -p relega-device
cargo test --locked -p relega-room --features cbor-fixtures
cargo test --locked -p relega --no-default-features --features telegram --example esp32
cargo relega test agents
```

### ESP32-C3 и ESP32-C6 (RISC-V, используется `rust-toolchain.toml`)

```sh
rustup target add riscv32imc-unknown-none-elf riscv32imac-unknown-none-elf

cargo esp32c3
cargo esp32c6
cargo room-c3
cargo room-c6

cargo build --locked --release -p relega-cluster --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-core --no-default-features --features cbor --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-device --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
cargo build --locked --release -p relega-room --features cbor --lib --example device --target riscv32imc-unknown-none-elf --target riscv32imac-unknown-none-elf
```

### Классический ESP32 (Xtensa, требуется `espup`)

```sh
cargo install espup --locked --version 0.19.0
espup install --targets esp32 --toolchain-version 1.100.0.0 --skip-version-parse
. "$HOME/export-esp.sh"

cargo +esp esp32
cargo +esp room-esp32
cargo +esp build --locked --release -p relega-core --no-default-features --features cbor --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
cargo +esp build --locked --release -p relega-device --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
```

Сборку `relega-cluster` проверяйте отдельно. На Xtensa с тулчейном `1.100.0.0` LLVM может остановиться с ошибкой `Cannot select` при оптимизации этого крейта. В [прогоне CI](https://github.com/bondiano/relega/actions/runs/53174992970/job/164665462986) оба примера выше (`esp32` и `room-esp32`) собрались до сбоя.

```sh
cargo +esp build --locked --release -p relega-cluster --target xtensa-esp32-none-elf -Zbuild-std=core,alloc
```

### Настройка зависимостей прошивки

В примерах ниже копия Relega 0.4.0 лежит рядом с проектом в `../relega`. Для Telegram-бота на ESP32 включите фичу `telegram`.

```toml
[dependencies]
relega = { path = "../relega", default-features = false, features = ["telegram"] }
```

Для устройства без Telegram с `RoomBot`, CBOR, `FlashStore` и MQTT 5 подключите пример комнаты и библиотеку для устройств.

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false, features = ["cbor"] }
relega-device = { path = "../relega/crates/device" }
relega-room = { path = "../relega/examples/room", features = ["cbor"] }
```

## 5. Граница доказательности: хост против реального железа

Тесты на хосте и кросс-сборки в CI доказывают компиляцию под `#![no_std]`, совместимость ABI, соответствие сетевому формату CBOR, смоделированное восстановление флеш-памяти после обрыва питания (`MemoryFlash`) и корректную работу конечного автомата MQTT 5. Они **не** прошивают устройство и не проверяют реальный износ NVS/SPI-флеш, пики потребления кучи Wi-Fi/TLS или реальные тайминги просадок питания (brownout) на кристалле. Прежде чем заявлять гарантии хранения или сети для конкретной модели платы, измерьте размер бинарника, расход стека, пиковую кучу и восстановление после физического отключения питания непосредственно на этой плате.
