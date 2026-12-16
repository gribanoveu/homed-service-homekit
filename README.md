# homed-homekit

Небольшой сервис для роутера Keenetic (Entware): читает устройства HOMEd по
MQTT и публикует их в Apple Home как HAP-мост (HomeKit Accessory Protocol).
Один статически собранный бинарник `mipsel-unknown-linux-musl`; веб-интерфейс —
плагин для `homed-web` с QR-кодом сопряжения, кодом и списком устройств.

Документация проекта:

- [AGENTS.md](AGENTS.md) — контракты, архитектура, детали hap-rs и сборки.
- [ROADMAP.md](ROADMAP.md) — что сделано в MVP и что осталось за его рамками.
- [CHANGELOG.md](CHANGELOG.md) — изменения.

## Возможности

- `Lightbulb`: включение/выключение, яркость (`Brightness`), если в HOMEd у
  света есть `level`, цвет RGB (Hue/Saturation) и цветовая температура
  (`ColorTemperature`, mired 153..370), если в expose лампы есть `color` и
  `colorTemperature`. В config-режиме возможности включаются полями
  `color = true` и `color_temperature = true`.
- `Switch` и `Outlet`: включение/выключение. `Outlet` выбирается в конфиге:
  `kind = "switch"`, `switch_kind = "outlet"`.
- Встроенный выключатель «Сопряжение Zigbee» (`zigbee/permit-join`) всегда
  добавляется в HomeKit автоматически: включение разрешает подключение Zigbee-
  устройств в HOMEd (`setPermitJoin`), выключение закрывает сопряжение; состояние
  зеркалит `permitJoin` из `status/zigbee` (включая автоматическое закрытие по
  таймауту HOMEd). Это не устройство HOMEd — в HOMEd ничего создавать не нужно.
- Кнопки и пульты (HOMEd expose `action`, read-only): `singleClick`/`doubleClick`/
  `hold` приходят в HomeKit как `StatelessProgrammableSwitch` (события 0/1/2) и
  используются как триггеры автоматизаций Apple Home (в списке аксессуаров моста
  Apple Home их плитками не показывает — ищите в автоматизации «Аксессуар управляется»
  или в разделе «Другое» комнаты). В discovery кнопками экспортируются только
  чисто кнопочные устройства (пульты/кнопки без switch/light/датчика): многокнопочный
  пульт (безымянные action-endpoint'ы `1`..`N`) — один аксессуар «Пульт» с Service Label
  и кнопками `Кнопка 1`..`Кнопка N`; кнопки выключателей (`41`/`42`/`51` и общий
  `switch`+`action`) не экспортируются — выключатели остаются обычными плитками.
- Виртуальные ИК-кнопки (`kind = "ir_button"`): плитка-переключатель в Apple Home,
  по включению отправляет в HOMEd `td` `{"irCode":"<код>"}` на базовый endpoint
  ИК-передатчика (например Tuya TS1201) и возвращается в Off. Код хранится в
  `ir_code` в `config.toml`; для нескольких кнопок на одном передатчике
  используйте разные sub-endpoint'ы (`zigbee/<ieee>/ir-tv-on`). В discovery-режиме
  такие виртуальные кнопки добавляются к найденным устройствам.
- Read-only датчики (`fd` → HAP, без управления из Home): `contact`
  (открытие), `motion`, `occupancy`, `temperature`, `humidity`, `illuminance`,
  `waterLeak`/`leak`, `smoke`, `carbonMonoxide`, `co2` (порог тревоги 1000 ppm),
  качество воздуха `pm25`/`pm10`/`voc` (`AirQualitySensor` с общим уровнем и
  плотностями PM2.5/PM10/VOC); опционально сервис `Battery` (`battery`/`batteryLow`),
  `StatusTampered` (`tamper`) и `StatusFault` (`fault`). Несколько датчиков на
  одном endpoint объединяются в один HAP-аксессуар с несколькими сервисами.
- Шторы, рольставни, жалюзи и гаражные ворота (HOMEd expose `cover`): шторы/
  рольставни/окна — `WindowCovering` (текущее и целевое положение 0..100 %, `PositionState`,
  остановка через `HoldPosition`), ворота и калитки (`cover = "garage"`/`"gate"`) —
  `GarageDoorOpener` (открыто/закрыто, команды open/close); опция `invertCover`
  учитывается. Изменения из Home уходят в HOMEd как `td` `position` и `cover`
  (`open`/`close`/`stop`).
- Термостаты (`thermostat` expose, например Sonoff TRVZB): HAP `Thermostat` с текущей
  и целевой температурой, режимом Off/Heat/Cool/Auto, диапазоном и шагом уставки из
  expose (`targetTemperature`), статусом нагрева (`running`) и батареей (`battery`);
  изменения из Home уходят в HOMEd как `td` `targetTemperature`/`systemMode`.
- Два источника списка устройств:
  - `config` — явные записи `[[device]]` в порядке конфига;
  - `discovery` — устройства HOMEd с включённой галочкой **Discovery** и
    поддерживаемым expose `light`/`switch`/`thermostat`/`cover` или read-only датчика
    (`temperature`, `humidity`, `illuminance`, `motion`, `occupancy`,
    `contact`, `waterLeak`, `smoke`, `carbonMonoxide`, `co2`, `pm25`/`pm10`/`voc`;
    diagnostic-датчики пропускаются; `action` даёт кнопки).
- Многоканальные устройства (числовые sub-endpoint'ы `"1"`, `"2"`, ...) в
  discovery-режиме разворачиваются в отдельные HomeKit-устройства
  (`Выключатель кухня Left`, `Выключатель кухня Right`).
- Двусторонняя синхронизация с HOMEd через MQTT с защитой от обратной петли.
- Плагин `homed-web` «HomeKit»: QR-код `X-HM://`, 8-значный код, инструкция
  добавления, перезапуск сервиса, сброс сопряжения, управление логированием
  (выключить/включить/очистить логи), таблица устройств, переименование для HomeKit
  и ссылка на оригинальное устройство в HOMEd Web.
- Бэкап и восстановление: скрипт `/opt/sbin/homed-homekit-backup`
  (`backup`/`list`/`restore`) сохраняет `config.toml` и весь HAP storage
  в каталог-снимок с правами `0700`/`0600`.
- Сохранение HAP-идентичности, `aid_map.json` и `device_names.json` в
  `storage_dir`; `aid` стабильны между перезапусками.

### Ограничения MVP

- Только лампы (`On`, `Brightness`, цвет RGB и цветовая температура),
  коммутаторы/розетки (`On`), термостаты, шторы/ворота, read-only датчики и кнопки/пульты (`action`) из
  списка выше. Нет вентиляторов, увлажнителей/осушителей, очистителей воздуха,
  замков, сцен и энергомониторинга;
  `linkQuality` пока не маппится, датчики и кнопки не управляются из Home.
  Кнопки только присылают события нажатий (для
  автоматизаций нужен хаб Apple Home), батарея пульта и неизвестные типы нажатий
  (например `tripleClick`) не отображаются.
- Discovery читается при старте сервиса: после изменения галочки Discovery или
  списка устройств нажмите **Restart service** на вкладке HomeKit (или
  перезапустите сервис). При старте сервис ждёт до 10 с статусы известных
  HOMEd-сервисов (из `aid_map.json`, `device_names.json` и overrides), чтобы
  после перезагрузки роутера не поднять мост с неполным списком; обычный
  перезапуск с retained-сообщениями занимает около 0.3 с.
- HOMEd-сервисы должны работать с `names = false` (стабильные id: zigbee IEEE
  address, custom id); сервисы с `names = true` в discovery пропускаются.
- Discovery-устройства без поддерживаемого `light`/`switch`/датчика на
  `common` (или на числовом sub-endpoint'е) пропускаются.
- Один HAP-мост, до **149** устройств-аксессуаров (плюс сам мост = 150
  аксессуаров — лимит HAP); встроенный выключатель «Сопряжение Zigbee» входит в
  это число.
- HAP-код всегда 8 цифр (`XXX-XX-XXX`); 11-значный формат `XXXX-XXX-XXXX` —
  Matter, для HAP не поддерживается.
- MQTT-брокер локальный, без TLS (`rumqttc` собран с `default-features = false`).
- Apple TV — хаб Apple Home. Сервис не может быть хабом, создавать сцены и
  автоматизации Apple Home или управлять Apple TV. Комнаты, избранное и имена,
  изменённые внутри Apple Home, хранятся в Home и не задаются через HAP.
- Один мост; несколько мостов и больше 149 устройств — в
  [ROADMAP.md](ROADMAP.md).

## Требования

- Keenetic с Entware (`/opt`), MIPS32r2 soft-float (`mipsel-unknown-linux-musl`)
  — целевая платформа — Keenetic Viva KN-1913 (MT7621A).
- Локальный MQTT-брокер (`mosquitto`) на `127.0.0.1:1883`.
- HOMEd (`homed-common`, `homed-web`, сервисы устройств, например
  `homed-zigbee`, `homed-custom`), `homed-web` 2.26+ для вкладки HomeKit.
- Устройства HOMEd с expose `light`/`switch` (для discovery — с включённой
  галочкой Discovery).
- Для сборки: Rust и Docker (кросс-сборка через `messense/rust-musl-cross`),
  либо просто готовый бинарник на роутере.

## Сборка

Локальные проверки:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
```

`cargo test` — unit-тесты без сети, MQTT и HAP. Запуск с локальным конфигом:

```bash
HOMED_HOMEKIT_CONFIG=config.toml cargo run
```

Имя файла конфигурации выбирается так: первый аргумент командной строки, затем
переменная `HOMED_HOMEKIT_CONFIG`, иначе `config.toml` в текущей директории.

### Кросс-сборка для роутера

Для `mipsel-unknown-linux-musl` в rustup нет `std`, поэтому используется
OrbStack/Docker с soft-float musl toolchain из `musl.cc`:

```bash
# один раз: распаковать https://musl.cc/mipsel-linux-muslsf-cross.tgz в /tmp/mipsel-sf
docker run --rm --platform linux/amd64 \
  -v "$PWD":/home/rust/src \
  -v /tmp/mipsel-sf:/opt/sf \
  -v /tmp/hh-cross-target-sf:/target \
  -e CARGO_TARGET_DIR=/target \
  -e PATH=/opt/sf/mipsel-linux-muslsf-cross/bin:/root/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
  -e CARGO_TARGET_MIPSEL_UNKNOWN_LINUX_MUSL_LINKER=mipsel-linux-muslsf-gcc \
  -e RUSTFLAGS="-C target-feature=+crt-static -C link-self-contained=no -L native=/tmp/extra" \
  messense/rust-musl-cross:mipsel-musl \
  sh -c 'mkdir -p /tmp/extra && cp /opt/sf/mipsel-linux-muslsf-cross/lib/gcc/mipsel-linux-muslsf/11.2.1/libgcc_eh.a /tmp/extra/libunwind.a && cargo build --release --target mipsel-unknown-linux-musl -Z build-std=std,panic_abort --bin homed-homekit'
```

Результат:
`/tmp/hh-cross-target-sf/mipsel-unknown-linux-musl/release/homed-homekit`.
Важно: `-lunwind` закрывается soft-float архивом `libgcc_eh.a` тулчейна,
переименованным в `/tmp/extra/libunwind.a`; `libunwind.a` из rustlib
self-contained собран hard-float и ломает float-конверсии на роутере.
Строка `RUSTFLAGS` должна оставаться побайтно одинаковой между запусками, иначе
cargo пересоберёт всё. Подробности про `libunwind.a`, проверку ELF (`file`,
`objdump -s -j .MIPS.abiflags`) и локальные патчи `vendor/hap` и `vendor/libmdns`
— в [AGENTS.md](AGENTS.md).

## Установка на роутер (Entware)

Пример раскладки:

| Что | Куда |
|---|---|
| Бинарник | `/opt/sbin/homed-homekit` (755) |
| Конфиг | `/opt/etc/homed-homekit/config.toml` |
| Данные HAP | `/opt/etc/homed-homekit/` (`config.json`, `pairings/`, `setup_id`, `aid_map.json`, `device_names.json`, ...) |
| Init-скрипт | `/opt/etc/init.d/S99homed-homekit` (из `packaging/S99homed-homekit`) |
| Плагин homed-web | `/opt/share/homed-web/plugin/` (`js/homekit.js`, `js/qrcode.js`, `css/homekit.css`, `html/homekit/page.html`) |
| Лог | `/opt/var/log/homed-homekit.log` (ротация в `.log.1` при 1 МиБ) |

`[hap].storage_dir` должен быть на постоянной памяти (не tmpfs), права:
каталог `0700`, файлы `0600`, владелец `root:root`.

```sh
# на роутере
/opt/etc/init.d/S99homed-homekit start
/opt/etc/init.d/S99homed-homekit status
/opt/etc/init.d/S99homed-homekit restart
/opt/etc/init.d/S99homed-homekit stop
```

`S99homed-homekit` запускает демон под маленьким supervisor-циклом: код выхода
**75** означает «перезапустить» (Reset pairing, Restart service, переименование
устройства); любой другой код останавливает цикл. При загрузке роутера
`rc.unslung` запускает скрипт автоматически. Файлы плагина `homed-web`
сканируются на каждый запрос `index.html`, перезапуск `homed-web` после
копирования плагина не нужен.

При копировании storage с macOS через `tar` отключите AppleDouble
(`COPYFILE_DISABLE=1 tar`), затем сделайте `chown -R root:root`, удалите `._*`
и выставьте права `0700/0600`.

## Конфигурация

Скопируйте [config.example.toml](config.example.toml) в `config.toml`
(`config.toml` в `.gitignore`, секреты не коммитятся).

```toml
[mqtt]
host = "127.0.0.1"
port = 1883
client_id = "homed-homekit"
prefix = "homed"
# username = "homed"
# password = "secret"

[hap]
name = "HOMEd Bridge"
pin = "11122333"
port = 51826
# host = "192.168.1.1"
storage_dir = "/opt/etc/homed-homekit"

[devices]
source = "discovery"   # по умолчанию "config"

[[device]]
name = "Выключатель Aqara"
endpoint = "zigbee/54:ef:44:10:01:6e:d5:d6"
kind = "switch"
# switch_kind = "outlet"

# [[device]]
# name = "Открытие шкаф"
# endpoint = "zigbee/40:30:59:ff:fe:76:c6:b3"
# kind = "sensor"
# sensors = ["contact"] # temperature, humidity, illuminance, motion, occupancy, contact, leak, smoke, carbon_monoxide, carbon_dioxide
# battery = true         # добавить HAP-сервис Battery (battery/batteryLow); в discovery определяется само

# [[device]]
# name = "ТВ включить"
# endpoint = "zigbee/b0:e8:e8:ff:fe:44:7c:06/ir-tv-on" # уникальный sub на кнопку; команда уйдёт на базовый endpoint
# kind = "ir_button"
# ir_code = "BASE64_IR_CODE_FROM_HOMED"
```

- `[mqtt]`: адрес локального брокера, `client_id` (не запускайте второй
  экземпляр с тем же `client_id`), префикс топиков HOMEd, опционально
  `username`/`password`.
- `[hap].name`/`pin` используются только при создании новой HAP-идентичности;
  после первого запуска побеждает сохранённый `storage_dir/config.json`.
  Менять имя моста, PIN или device id после сопряжения нельзя — Home потеряет
  мост.
- `[hap].port` — TCP-порт HAP (по умолчанию в hap-rs 32000, поэтому здесь
  задан 51826). `[hap].host` — LAN-IP для привязки и mDNS; если не задан,
  берётся первый non-loopback интерфейс.
- `pin` — ровно 8 цифр, не `12345678`, не `87654321` и не все одинаковые.
- `[devices].source`:
  - `config` — устройства из `[[device]]` в порядке списка; после сопряжения
    новые устройства можно только **дописывать в конец** (порядок = `aid`).
  - `discovery` — при старте читаются retained `status`/`expose` HOMEd; в Home
    попадают `active`-устройства с `discovery = true` и поддерживаемым
    `light`/`switch`/датчиком. `[[device]]` в этом режиме не выбирает
    устройства, а задаёт override имени/типа/яркости/датчиков для endpoint'а
    (включая sub-endpoint `zigbee/<ieee>/1`) и порядок первичного заполнения
    `aid_map.json`.
- `kind = "sensor"`: `sensors` — непустой список типов датчиков
  (`temperature`, `humidity`, `illuminance`, `motion`, `occupancy`, `contact`,
  `leak`, `smoke`, `carbon_monoxide`, `carbon_dioxide`); `battery = true`
  включает сервис Battery. В `discovery` эти поля заполняются из expose
  автоматически (элементы с `diagnostic: true` пропускаются).
- `kind = "ir_button"`: обязательный непустой `ir_code` (base64-код ИК-команды
  из HOMEd `irCode`); `brightness`/`color`/`color_temperature`/`switch_kind`/
  `sensors`/`battery` запрещены. Endpoint можно задать с уникальным sub-сегментом:
  команда уйдёт на базовый endpoint (без sub). В discovery-режиме виртуальные
  кнопки не используются как overrides и добавляются в конец списка.
- Имена устройств в Apple Home не должны содержать скобки `()` — Home их
  отвергает; discovery сам генерирует имена без скобок (`Left`/`Right`,
  числовой суффикс ` 2`, ` 3`, ...).
- Валидация конфига: непустой список устройств, ≤149, уникальные endpoint'ы и
  имена, корректный PIN/порт/префикс/хост.

## Discovery-режим и HOMEd Web

1. В HOMEd Web включите **Discovery** у нужных устройств (это флаг HOMEd для
   Home Assistant MQTT Discovery; здесь он используется как выбор для HomeKit).
2. Убедитесь, что сервис HOMEd (например `zigbee`, `custom`) работает с
   `names = false`.
3. В `config.toml` задайте `[devices] source = "discovery"` и при необходимости
   overrides в `[[device]]`.
4. Перезапустите сервис (или нажмите **Restart service** во вкладке HomeKit) —
   список перечитывается при старте.

Как формируются устройства:

- expose `light`/`switch`/датчика на `common` → одно устройство `service/<id>`;
  для датчика один аксессуар может содержать несколько сервисов (например,
  `TemperatureSensor` + `HumiditySensor` + `Battery`);
- числовые sub-endpoint'ы (`"1"`, `"2"`, ...) с `light`/`switch`/датчиком →
  отдельные устройства `service/<id>/<sub>`;
- имена sub-endpoint'ов: `<имя устройства HOMEd> <options.name или sub>` без
  скобок; дубликаты получают суффикс ` 2`, ` 3`, ...;
- устройства без поддерживаемого expose и сервисы с `names = true`
  пропускаются; diagnostic-датчики (например, внутренняя температура
  выключателя) пропускаются;
- встроенный выключатель «Сопряжение Zigbee» добавляется в список всегда
  (в обоих режимах `config`/`discovery`) и получает очередной `aid` в конце;
- у датчиков `contact` в HOMEd означает `true = открыто`, `false = закрыто`
  (так же в `homed-web`), в HAP это `ContactSensorState`: 1 = открыто, 0 = закрыто;
  `co2` (ppm) даёт `CarbonDioxideLevel` и `CarbonDioxideDetected = 1` при
  значении ≥ 1000 ppm; `batteryLow` при отсутствии выводится как `battery < 20`;
- яркость у света включается, только если в expose есть `options.light` с
  `level`; RGB-цвет — если есть `color`; цветовая температура — если есть
  `colorTemperature` (для discovery возможности определяются автоматически;
  в config-режиме — поля `color = true` / `color_temperature = true`).

После переключения Discovery/добавления устройств в HOMEd нужен перезапуск
сервиса: Discovery — снимок на старте. Чтобы после перезагрузки роутера мост
не стартовал с неполным списком, discovery ждёт до 10 секунд статусы HOMEd-
сервисов, endpoint’ы которых уже известны из `aid_map.json`,
`device_names.json` или `[[device]]`. Если сервис удалён из HOMEd, а его
endpoint остался в `aid_map.json`, первый старт может подождать до 10 секунд.

## HAP-идентичность, aid и переименование

В `[hap].storage_dir` хранятся:

- `config.json`, `pairings/` — HAP-идентичность и сопряжённые контроллеры
  hap-rs. Удаление `pairings/` или всего `storage_dir` — factory reset:
  Home нужно сопрягать заново (имя моста, PIN и `setup_id` при этом
  сохраняются, если удалить только `pairings/`).
- `setup_id` — 4 символа `0-9A-Z` для QR-кода; создаётся один раз.
- `aid_map.json` — постоянная карта `endpoint → aid` (`aid` 2..150; мост — 1).
  Ключ — endpoint, а не имя, поэтому переименование не меняет `aid`. Файл
  бэкапьте вместе с HAP storage: удаление/повреждение может переназначить
  `aid` и сломать комнаты/сцены/автоматизации Home.
- `device_names.json` — переименования для HomeKit из веб-интерфейса:
  `{"endpoint": "Новое имя"}`. Применяются поверх имён HOMEd/конфига при старте;
  `aid` не меняются. Оригинальное имя из HOMEd остаётся в `original_name`
  статуса и показывается серой ссылкой в интерфейсе.

При каждом старте HAP `configuration_number` (`c#`) увеличивается и сохраняется,
чтобы Apple Home перечитал `/accessories` и подхватил новые имена/изменения.
Живого переименования через `Name` без рестарта нет (эта характеристика HAP
только на чтение, без событий); это ограничение описано в
[ROADMAP.md](ROADMAP.md).

## Бэкап и восстановление

Скрипт `/opt/sbin/homed-homekit-backup` (исходник —
`packaging/homed-homekit-backup`) сохраняет `config.toml` и весь HAP storage
(`config.json`, `pairings/`, `aid_map.json`, `device_names.json`, `setup_id`,
`aid_cache.json`, `misc/`). На роутере BusyBox `tar` не умеет создавать
архивы, поэтому снимок — это обычный каталог, который копируется через
`scp -r`:

```sh
# создать снимок в /opt/etc/homed-homekit-backups/homed-homekit-YYYYMMDD-HHMMSS/
homed-homekit-backup backup

# список снимков
homed-homekit-backup list

# восстановить (спросит подтверждение; --yes для неинтерактивного запуска)
homed-homekit-backup restore /opt/etc/homed-homekit-backups/homed-homekit-YYYYMMDD-HHMMSS
```

Снимки создаются с правами `0700` на каталоги и `0600` на файлы (в том числе
`pairings/`) и содержат ключи сопряжений: не публикуйте их в MQTT/homed-web и
не коммитьте; для копии на компьютер используйте
`scp -r root@192.168.1.1:/opt/etc/homed-homekit-backups/homed-homekit-... .`.
Перед восстановлением скрипт останавливает сервис, сохраняет текущее
состояние снимком `homed-homekit-pre-restore-*`, заменяет файлы, выставляет
права `0700`/`0600` и запускает сервис обратно. Для переноса на другой роутер
скопируйте каталог-снимок в `/opt/etc/homed-homekit-backups/` (или задайте
`HOMED_HOMEKIT_STORAGE_DIR`) и выполните `restore`.

## Вкладка HomeKit в homed-web и MQTT-команды

Сервис публикует retained-топики HOMEd:

- `{prefix}/status/homekit` — `version`, `name`, `code` (`111-22-333`),
  `setup_uri` (`X-HM://...`), `host`, `port`, `paired`, `logging`,
  `devices[{name, original_name, endpoint, kind}]`.
- `{prefix}/service/homekit` — `{"status":"online"}`, с offline last-will.

Вкладка HomeKit в homed-web:

- QR-код и код сопряжения, инструкция добавления моста;
- **Restart service** — перезапуск без потери сопряжений (перечитывает
  Discovery/MQTT/HAP);
- **Reset pairing** — подтверждение, удаляет `pairings/` (Home теряет мост,
  код/QR и `setup_id` сохраняются для повторного сопряжения);
- строка **Logging**: Enabled/Disabled, **Disable logging** / **Enable logging**
  (создаёт/удаляет `<storage_dir>/logging_off` и перезапускает сервис) и
  **Clear logs** (подтверждение, обнуляет текущий лог и удаляет ротационные
  файлы `.log.*`);
- таблица устройств: имя, серая ссылка на оригинальное имя устройства в HOMEd
  Web (`/#<service>?device=<device_id>`), endpoint и тип;
- **карандаш** рядом с именем открывает inline-поле с **Save** / **Cancel**
  (Enter сохраняет, Escape отменяет). Проверка имени: непустое, ≤64 символа,
  без `()` и управляющих символов, уникальное среди текущих устройств.
  После Save сервис сохраняет имя в `device_names.json` и перезапускается,
  чтобы Apple Home перечитал аксессуары.

Команды из homed-web идут в `{prefix}/command/homekit`:

| action | payload | Действие |
|---|---|---|
| `restart` | `{"action":"restart"}` | Выход с кодом 75, supervisor перезапускает сервис; pairing не трогается. |
| `resetPairing` | `{"action":"resetPairing"}` | Удаляет файлы в `<storage_dir>/pairings`, выход с кодом 75. |
| `renameDevice` | `{"action":"renameDevice","endpoint":"...","name":"..."}` | Валидирует имя, сохраняет в `device_names.json`, выход с кодом 75. |
| `setLogging` | `{"action":"setLogging","enabled":false}` | Создаёт/удаляет `<storage_dir>/logging_off`, выход с кодом 75; `S99` перезапускает сервис с выводом в лог или `/dev/null`. |
| `clearLogs` | `{"action":"clearLogs"}` | Обнуляет текущий `/opt/var/log/homed-homekit.log` и удаляет `homed-homekit.log.*`. |

## Сопряжение с Apple Home

1. Откройте homed-web → вкладка **HomeKit**, убедитесь, что статус
   **Not paired**, и отсканируйте QR-код в Apple Home (или введите 8-значный
   код вручную).
2. После добавления моста все дочерние аксессуары появляются в Home
   автоматически; отдельного сопряжения каждого устройства не требуется.
3. Apple TV — хаб Home. Удалённый доступ и автоматизации Home работают через
   хаб; сам сервис хабом быть не может.
4. Комнаты, избранное и имена, заданные внутри Home, хранятся в Home. Если
   переименовать устройство в Home вручную, Home может оставить своё имя
   (`ConfiguredName`) поверх имени из моста.
5. QR-код работает только для ещё не сопряжённого моста. Для повторного
   сопряжения другого телефона нажмите **Reset pairing** (или удалите
   `pairings/`), затем используйте тот же QR/код.

## Диагностика и логирование

По умолчанию сервис пишет в `/opt/var/log/homed-homekit.log` (stdout/stderr
через init-скрипт) с фильтром `homed_homekit=info,hap=info`, ротация при 1 МиБ
в `.log.1`. Логированием можно управлять из вкладки HomeKit в homed-web
(`Disable logging` / `Enable logging` / `Clear logs`): выключение создаёт
`<storage_dir>/logging_off`, после чего `S99homed-homekit` запускает демон с
`RUST_LOG=off` и перенаправляет вывод в `/dev/null` (настройка сохраняется
после перезагрузки); `Clear logs` очищает текущий лог и удаляет
`homed-homekit.log.*`. Лог-файл задаётся `HOMED_HOMEKIT_LOG_FILE` (S99
экспортирует его). Можно также задать `RUST_LOG` вручную:

```sh
# выключить всё логирование
RUST_LOG=off /opt/etc/init.d/S99homed-homekit restart

# подробный debug для сопряжения/mDNS/HAP
RUST_LOG=homed_homekit=info,hap=debug /opt/etc/init.d/S99homed-homekit restart

# только ошибки/предупреждения
RUST_LOG=warn /opt/etc/init.d/S99homed-homekit restart
```

`S99homed-homekit` наследует `RUST_LOG` при запуске; после перезагрузки роутера
без переменной вернётся фильтр по умолчанию.

Проверка mDNS на Mac/в локальной сети:

```sh
dns-sd -L "HOMEd Bridge" _hap._tcp local.
```

В TXT должны быть `c#=...`, `sh=...`, `sf=0/1`; SRV target —
`homed-bridge-<device id>.local`. Если mDNS не найден, проверьте, что
`[hap].host` указывает на LAN-интерфейс, а не на WAN/ppp0.

Полезно помнить:

- Не публикуйте тестовые сообщения в `{prefix}/fd/...` на живом брокере: HOMEd
  подмешивает входящий `fd` в своё состояние.
- Не запускайте локальный экземпляр с тем же `client_id`, что и сервис на
  роутере — MQTT-клиенты выбьют друг друга.
- Секреты (`config.toml`, `pairings/`, MQTT-пароли, ключи HOMEd Zigbee) не
  должны попадать в репозиторий, логи или наружу.

## Лицензия

Указана в `Cargo.toml`: `MIT OR Apache-2.0`.
