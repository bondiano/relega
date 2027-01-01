---
title: "Переносимые stateful-агенты (без Telegram)"
description: "Реестр акторов без Telegram, демо комнаты с WebSocket и проверка передачи владения переносимым агрегатом."
sidebar:
  label: "Переносимые агенты без Telegram"
---

Ядро Relega (`relega-core`) и рантайм по ключам поверх Tokio (`relega-tokio`) при отключённых фичах по умолчанию не тянут зависимости Telegram, HTTP или баз данных. Вы определяете собственный тип события `M`, состояние `S` и ключ актора `K`, а затем подключаете любой нужный канал: WebSockets, Discord, Telegram, UART/MQTT на ESP32 или внутренний поток событий.

![Жизненный цикл актора, приём в FIFO-очередь на каждый ключ, супервизия и плавное дренирование](/relega/diagrams/d2/02-actor-lifecycle-supervision.svg)

## 1. Запуск локального WebSocket-агента

Запустите анонимное WebSocket-демо из корня репозитория с помощью [зафиксированного тулчейна Rust](https://github.com/bondiano/relega/blob/main/rust-toolchain.toml). Токен и база данных не требуются:

```sh
cargo run --locked -p relega-webchat
```

Откройте `http://127.0.0.1:3000/` в браузере:

1. Отправьте `/name`, введите `Anya` и дождитесь подтверждения. Нажмите **Reconnect** и ответьте `yes`. Отправьте `/name` снова, чтобы увидеть сохранённое имя: актор пережил WebSocket-соединение.
2. Отправьте `/visit` дважды, переподключитесь и отправьте команду ещё раз. Счётчик достигнет `3`. Кнопка **New chat** создаёт отдельную комнату, где первое посещение считается как `1`.
3. Перезапустите сервер и снова введите тот же ID разговора. Живого актора больше нет. В этом и состоит разница между переподключением к живому актору в памяти и [восстановлением состояния после сбоев](/relega/ru/docs/messaging/#recovery).

[WebSocket-сервер на Axum](https://github.com/bondiano/relega/blob/main/examples/webchat/src/main.rs) сопоставляет каждому диалогу `Address` и передаёт канал ответа в `RoomBot`. Пример ниже показывает только выбор ключа и работает без сети. Создайте отдельный проект с зависимостями из следующего раздела.

```rust
use std::time::Duration;
use relega_core::bot::Bot;
use relega_core::domain::Address;
use relega_tokio::Registry;

struct Input {
    session: String,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let program = Bot::<(), (), _, Input>::new(());
    let actors = Registry::keyed(program, || (), |input: &Input| {
        Some(Address {
            namespace: 1,
            id: input.session.clone(),
        })
    })
    .max_actors(256)
    .start()?;

    let input = Input { session: "room-1".into() };
    assert!(actors.try_dispatch(input).is_ok());
    assert!(actors.shutdown(Duration::from_secs(5)).await);
    Ok(())
}
```

`relega-webchat` доверяет ID от клиента и работает на loopback с таймаутом простоя 30 минут. Многопользовательские комнаты с аутентификацией, подключаемыми ботами (`room-bot`, `timer-bot`), эфемерными сигналами набора (`SignalQueue`), личными таймерами неактивности (`ActorTimers`), живой инспекцией `/debug/actors`, двухфазным воспроизведением курсора (`last_cursor` / `Gap`), опциональным восстановлением через SQLite WAL и живой передачей владения в кластере из 3 голосующих узлов смотрите в [`examples/webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md). Полезны также [тесты переподключения и изоляции WebChat](https://github.com/bondiano/relega/blob/main/examples/webchat/src/tests.rs).

## 2. Сборка с собственными событиями

Пути предполагают, что рядом с проектом в `../relega` лежит копия Relega 0.4.0. Для примера выше достаточно `relega-core`, `relega-tokio` и `tokio`. Для работы напрямую с `Actor<S, M>` достаточно `relega-core`.

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false }
# Для #[actor] и #[derive(BotCommands)]
# relega-macros = { path = "../relega/crates/macros" }
relega-tokio = { path = "../relega/crates/tokio", default-features = false }
# Опциональные помощники Axum WebSocket / health / inspector без зависимостей Telegram:
# relega-axum = { path = "../relega/crates/axum", default-features = false, features = ["ws"] }
tokio = { version = "1", features = ["rt", "macros"] }
```

Основные переносимые блоки (все без Telegram):

- **Описание поведения (`relega-core`, `relega-macros`):** `Actor<S, M>` обрабатывает по одному событию за раз для состояния `S` и пользовательского события `M`. Слэш-команды из любого текстового канала разбираются через `#[derive(BotCommands)]` и `BotCommands::parse_text`. Для типизированных акторов с несколькими операциями в Tokio пометьте локальный `impl MyActor` атрибутом `#[actor(key = K, state = S, deps = D, error = E)]` (`#[ask]` / `#[tell]` + `ActorCtx`), чтобы сгенерировать enum сообщений, `Plugin` и клонируемый дескриптор `<Actor>Ref` поверх `DynActors`.
- **Супервизия и рассылка (`relega-tokio`).** `Registry::keyed` и `Registry::keyed_with_init` выделяют каждому активному ключу ограниченную очередь. Ходы обрабатывает общий пул воркеров, поэтому простаивающий актор не занимает задачу Tokio. Объединяйте реестры, устойчивые акторы и топики `TopicHub` в `ActorSystem` для проверки готовности, упорядоченной остановки и получения снимков состояния.
- **Единое сохранение и репликация (`relega-storage`, `relega-tokio`, `relega-cluster-net`):** запускайте любой `Aggregate` за `DurableActors<A>` (фича `storage` в `relega-tokio`) (поверх `DynDurableHost`: память, SQLite WAL или PostgreSQL) или `ClusterAggregate<A>` (фича `worker` в `relega-cluster-net`) (реплицируемый кластер из 3 узлов). Оба реализуют `EntityExecutor<A>` / `DynEntityExecutor<A>`, поэтому обработчики приложения не зависят от локального или кластерного режима.
- **Работа по WebSockets (`relega-axum`, фича `ws`):** `serve_topic_ws` выполняет двухфазный цикл «сначала история, потом эфир» поверх `TopicHub` (выгружая снимки и любые пропущенные всплески событий перед переключением на ограниченную живую очередь с дедупликацией по курсору), а `health_router` и `inspector_router` открывают `/healthz` и `/debug/actors`.
- **Подключение любого канала:** файл [`examples/shared/profile.rs`](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) один раз реализует `Profile::step` и без изменений работает в [WebChat](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md), [WebRooms](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md), [Discord](https://github.com/bondiano/relega/blob/main/examples/discord/README.md), [Telegram](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) и [примере для ESP32](https://github.com/bondiano/relega/blob/main/examples/room/examples/device.rs). Каждый адаптер сам выбирает, как читать входы и доставлять ответы (см. [адаптеры каналов](/relega/ru/docs/architecture/#channel-adapters)).

Фасад `relega` с `default-features = false` также предоставляет независимое от каналов ядро `no_std`. Для минимального бота Telegram явно включите `features = ["telegram"]`, для рантайма без привязки к каналу — `features = ["tokio"]`.

## 3. Чистые агрегаты и тестирование смены владельца

Для состояния, которое должно оставаться согласованным при повторах, разрывах связи или передаче между воркерами, моделируйте изменения через [`Aggregate`](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs) (`decide` выдаёт факт в прошедшем времени или типизированный отказ без ввода-вывода; `evolve` применяет факт детерминированно).

[Пример комнаты](https://github.com/bondiano/relega/blob/main/examples/room/README.md) запускает один и тот же агрегат `Visit -> Visited` на локальном `#![no_std]`-устройстве, внутри WebChat и внутри симулятора реплицируемого кластера:

```sh
cargo test --locked -p relega-room --test replication
```

[Тест репликации](https://github.com/bondiano/relega/blob/main/examples/room/tests/replication.rs) отправляет `Visit(3)`, передаёт владение комнатой второму воркеру и отправляет `Visit(2)`, повторяя обе команды и перезапуская реплику. Локальный счётчик и все три симулируемые реплики сходятся на пяти посетителях.

[Тест переносимого датчика](https://github.com/bondiano/relega/blob/main/examples/room/tests/portable.rs) проверяет локальный контракт повторов `Entity`:

- Повторная отправка команды `42` с той же полезной нагрузкой возвращает `Duplicate`.
- Повторная отправка команды `42` с другим числом возвращает `Conflict`.
- Отправка команды `43`, пока факт команды `42` ждёт подтверждения, возвращает `Pending`.
- Сброс RAM удаляет локальную квитанцию; в надёжном хосте или кластере преемник продолжает работу из сохранённого состояния и отсекает эпоху предыдущего владельца.

По вопросам персистентности, гарантий доставки и многоузловой работы переходите к главам [Сообщения и восстановление](/relega/ru/docs/messaging/), [Хранение и персистентность](/relega/ru/docs/storage/), [Распределённые кластеры](/relega/ru/docs/cluster/) или [Встраиваемые системы и ESP32](/relega/ru/docs/esp32/).
