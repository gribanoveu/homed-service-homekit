# ROADMAP: что осталось за рамками MVP

Документ фиксирует текущее состояние MVP и полный список направлений, которые
остаются, если развивать `homed-homekit` дальше. MVP-контракт и принятые
ограничения описаны в [AGENTS.md](AGENTS.md), установка — в [README.md](README.md).

## Текущее состояние MVP (готово)

- `Lightbulb`: On, Brightness (если в HOMEd у света есть `level`), цвет RGB
  (Hue/Saturation) и цветовая температура (ColorTemperature, mired 153..370)
  по возможностям expose/конфига.
- `Switch` и `Outlet`: On; `Outlet` задаётся через `[[device]]`:
  `kind = "switch"`, `switch_kind = "outlet"`.
- Источник устройств: явный `[[device]]` (`source = "config"`) или HOMEd
  Discovery (`source = "discovery"`), включая многоканальные `light`/`switch`
  по числовым sub-endpoint'ам (`/1`, `/2`, ...).
- Двусторонняя синхронизация HOMEd ↔ HAP с loop guard.
- HAP-мост (fork `hap-rs` в `vendor/hap`), статический бинарник
  `mipsel-unknown-linux-musl`, mDNS с корректным интерфейсом и `sh=`,
  QR-сопряжение и 8-значный код в homed-web.
- Веб-вкладка HomeKit в homed-web: QR, код, инструкция, Restart service,
  Reset pairing, управление логированием (Disable/Enable logging, Clear logs),
  таблица устройств, переименование через карандаш + Save, серая ссылка на
  оригинальное имя устройства в HOMEd Web.
- Бэкап/восстановление `config.toml` и HAP storage скриптом
  `/opt/sbin/homed-homekit-backup` (`backup`/`list`/`restore`, каталоги-снимки
  с правами 0700/0600).
- `aid_map.json`, `device_names.json`, `setup_id`, `pairings/` в
  `[hap].storage_dir`; HAP `c#` увеличивается при старте, чтобы Apple Home
  перечитывал `/accessories` и подхватывал имена.
- Unit-тесты (121), `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`;
  проверено на роутере с Apple Home.
- Виртуальные ИК-кнопки (`kind = "ir_button"`): плитка-переключатель в Home,
  по включению отправляет `td` `{"irCode":"..."}` на базовый endpoint ИК-
  передатчика HOMEd (TS1201) и сбрасывается в Off; код хранится в `ir_code`,
  несколько кнопок — через уникальные sub-endpoint'ы.
- Кнопки/пульты (`action` → `StatelessProgrammableSwitch`, `singleClick`/`doubleClick`/`hold`):
  только для кнопочных устройств (многокнопочный пульт — один аксессуар с Service Label
  и кнопками 1..N); кнопки выключателей не экспортируются; `kind = "button"`;
  встроенный выключатель «Сопряжение Zigbee» автоматически добавляется в HomeKit и
  управляет `permitJoin` HOMEd Zigbee через `status/zigbee` и `command/zigbee`.
- Read-only датчики (`fd` → HAP): `contact`, `motion`, `occupancy`,
  `temperature`, `humidity`, `illuminance`, `waterLeak`/`leak`, `smoke`,
  `carbonMonoxide`, `co2` (порог 1000 ppm), качество воздуха `pm25`/`pm10`/`voc`
  (`AirQualitySensor` с CurrentAirQuality и плотностями), несколько сервисов
  в одном аксессуаре, `Battery` (`battery`/`batteryLow`), `StatusTampered`/`StatusFault`;
  discovery разбирает expose датчиков и пропускает diagnostic.
- Термостат (`thermostat` expose): HAP `Thermostat` (текущая/целевая температура,
  режимы Off/Heat/Cool/Auto, диапазон/шаг уставки из expose, статус нагрева, батарея),
  запись `td` `targetTemperature`/`systemMode` с loop guard; `kind = "thermostat"`
  в явном конфиге и discovery `thermostat` (проверено на Sonoff TRVZB).
- Шторы, рольставни и ворота (`cover` expose): HAP `WindowCovering` (Current/TargetPosition,
  PositionState, HoldPosition -> `cover: stop`, `invertCover`) и `GarageDoorOpener`
  (Current/TargetDoorState; `cover` open/close/stop), запись `td` `position`/`cover`
  с loop guard; моки HOMEd custom «Тест штора» и «Тест ворота».

## 1. Типы устройств и HAP-аксессуары

### Лампы

- [x] Цвет RGB (`color`, `colorMode = true`) → HAP Hue/Saturation.
- [x] Цветовая температура (`colorTemperature`, mired 153..370) →
  HAP ColorTemperature.
- [x] Переключение режимов CCT/RGB (`colorMode`), двусторонний маппинг
  `fd`/`td` и loop guard.
- [x] Разбор возможностей из expose (`options.light`: `color`,
  `colorTemperature`, ...), поля в `DeviceConfig`/`ExposeInfo`
  (`color`, `color_temperature`).
- [ ] Дополнительные режимы света, если появятся в HOMEd (эффекты, сцены
  устройства).

### Датчики (read-only, `fd` → HAP)

В `vendor/hap` уже есть генераторы аксессуаров под:
`temperature_sensor`, `humidity_sensor`, `carbon_dioxide_sensor`,
`carbon_monoxide_sensor`, `air_quality_sensor`, `light_sensor`,
`motion_sensor`, `occupancy_sensor`, `contact_sensor`, `leak_sensor`,
`smoke_sensor`.

- [x] Разбор соответствующих expose'ов в `domain/discovery.rs`
  (`temperature`, `humidity`, `illuminance`, `motion`, `occupancy`, `contact`,
  `waterLeak`/`leak`, `smoke`, `carbonMonoxide`, `co2`; diagnostic — мимо).
- [x] Read-only аксессуары (сервисы в одном HAP-аксессуаре, `pr`/`ev` без `pw`)
  и отображение значений в Home.
- [x] Батарея датчиков (`Battery`/`batteryLow` → `BatteryLevel`/`StatusLowBattery`),
  `StatusTampered` (`tamper`) и `StatusFault` (`fault`).
- [ ] Качество связи `linkQuality`: отдельной HAP-характеристики нет; при
  необходимости — порог в `StatusFault` (сейчас `StatusFault` только из `fault`).
- [x] `air_quality_sensor`: HOMEd `pm25`/`pm2_5`, `pm10`, `voc`/`tvoc`
  агрегируются в один `AirQualitySensor` с вычисленным `CurrentAirQuality`
  (по худшему из измеренных) и плотностями PM2.5/PM10/VOC.
- [x] Несколько expose'ов на одном HOMEd-устройстве (температура + влажность +
  батарея и т.п.) — один HAP-аксессуар с несколькими сервисами.

### Климат и вентиляция

- [x] Термостат (`thermostat` expose): HAP `Thermostat` — текущая и целевая
  температура, режим Off/Heat/Cool/Auto (по `systemMode.enum`), диапазон и шаг
  уставки, статус нагрева (`running`), батарея; запись `td`
  `targetTemperature`/`systemMode` с loop guard; `kind = "thermostat"` и
  discovery; проверено на Sonoff TRVZB.
- [ ] Вентилятор (`fan`, `fan_v2`): on/off, скорость, режим.
- [ ] Увлажнитель/осушитель.
- [x] Качество воздуха (`AirQualitySensor`): агрегация `pm25`/`pm2_5`, `pm10`,
  `voc`/`tvoc` в один сервис с `CurrentAirQuality` и плотностями PM2.5/PM10/VOC;
  проверено на моке «Тест качество воздуха».
- [ ] Очиститель воздуха (`air_purifier`): управление режимами и скоростью.
- [x] Двусторонний маппинг `td` и loop guard для реализованных типов (свет,
  выключатели, термостат, шторы); для новых типов — по мере добавления.

### Шторы, ворота, двери

- [x] `window_covering`: позиция `position` 0..100 и `cover` open/close/stop;
  Current/TargetPosition, PositionState, HoldPosition → `cover: stop`;
  `invertCover`, `kind = "cover"` и discovery; проверено на моке «Тест штора».
- [x] `garage_door_opener`: `cover` open/close/stop → Current/TargetDoorState,
  ObstructionDetected = false; discovery для `cover = "garage"`/`"gate"`;
  проверено на моке «Тест ворота».
- [ ] `door` (HAP `Door`) — не входит в текущий scope.
- [ ] Ограничения безопасности (подтверждения открытия, защита от случайного
  открытия ворот, блокировка управления) — сейчас только стандартные
  состояния HomeKit.

### Безопасность

- [ ] Охранная система (`security_system`) — режимы и статус.
- [ ] Замки: в сгенерированных аксессуарах `hap-rs` нет `lock_mechanism` —
  потребуется патч `vendor/hap` и явный opt-in, учитывая чувствительность
  функции.
- [x] Датчики дыма/протечки/CO как отдельные сервисы/аксессуары
  (`SmokeSensor`, `LeakSensor`, `CarbonMonoxideSensor`; см. раздел «Датчики»).

### Кнопки, сцены и действия

- [x] Expose `action` и `stateless_programmable_switch` /
  `stateful_programmable_switch` (реализованы `action` → `StatelessProgrammableSwitch`;
  stateful пока нет).
- [ ] Сцены и автоматизации Apple Home по-прежнему создаются только в самом
  Home; кнопки HOMEd можно пробрасывать как триггеры.

### Прочие типы и составные устройства

- [ ] Составные устройства (свет + датчик, розетка + энергомониторинг):
  сейчас один endpoint даёт либо свет/выключатель, либо read-only датчик
  (несколько сервисов датчиков на endpoint уже поддержано).
- [ ] Энергомониторинг: потребление, напряжение, ток (если HOMEd отдаёт
  свойства), child lock, индикация, импульсный режим.
- [ ] Wi-Fi router/satellite, smart speaker и прочие аксессуары из `vendor/hap`,
  если они появятся в HOMEd и будут нужны.
- [x] Виртуальные ИК-кнопки (`kind = "ir_button"`): `td` `{"irCode": ...}` на
  ИК-передатчик HOMEd (например Tuya TS1201), плитка Switch со сбросом в Off.
- [x] Многоканальные версии: числовые sub-endpoint'ы разбираются общим
  механизмом для `light`/`switch`, датчиков, термостатов и штор.

## 2. Discovery и HOMEd

- [ ] Динамическое обновление без рестарта: периодически/по событиям
  перечитывать retained `status`/`expose`, добавлять и удалять аксессуары на
  лету с сохранением `aid` и стабильных `iid`, бампить `c#` и обновлять mDNS.
- [ ] Автоматически подхватывать переименования и изменения expose в HOMEd
  без ручного Restart service, с учётом приоритета веб-переименований
  (`device_names.json`).
- [ ] Поддержка сервисов HOMEd с `names = true` (сейчас пропускаются из-за
  нестабильных endpoint'ов) через стабильный внутренний id/маппинг.
- [ ] Несколько HOMEd-инстансов/префиксов или брокеров (сейчас один `[mqtt]`).
- [ ] Отдавать в HAP `StatusFault`/`Active`/«No Response», если устройство
  offline/недоступно или потеряна связь с MQTT, вместо устаревшего состояния.
- [ ] Политика удаления устройств: очистка старых аксессуаров в Home и
  управление резервированием `aid` (сейчас aid'ы остаются занятыми).
- [ ] Больше 149 устройств / несколько мостов: отдельные HAP-порты, storage,
  aid-пространства и mDNS-имена.
- [ ] Внешний/удалённый MQTT с TLS и аутентификацией (сейчас
  `rumqttc` собран без TLS под локальный брокер).

## 3. Веб-интерфейс, имена, сопряжение

- [ ] Live-переименование без рестарта через `ConfiguredName` с
  event-уведомлениями; аккуратно патчить `hap-rs`, не сдвигая `iid`
  существующих характеристик (иначе сломаются комнаты и сцены Home).
- [ ] Кнопка сброса имени к оригинальному, массовое переименование, проверка
  конфликтов имён.
- [ ] Настройки устройств из веба: включить/выключить, тип
  `switch`/`outlet`, яркость, каналы, приоритет overrides — сейчас только
  конфиг/Discovery + рестарт.
- [ ] Управление сопряжениями: список контроллеров, удаление отдельного
  контроллера (сейчас только Reset pairing целиком), версия/статус,
  копирование кода/QR.
- [ ] UI для новых типов: иконки, поиск/фильтр, показ неподдерживаемых
  устройств Discovery и причин пропуска, нормальные ошибки/тосты.
- [ ] Комнаты, избранное и имена, изменённые внутри Apple Home, задаются только
  в Home: HAP не позволяет мосту назначить комнату или пропустить экран
  настройки Home. Это ограничение Apple Home, а не задача сервиса.

## 4. hap-rs и HAP-ядро

- [ ] Сопровождение форка `vendor/hap`: фиксация локальных патчей (mDNS,
  `sh`, TCP-фреймы, CRLF, setup hash, `homed-bridge-*.local`) и план обновления
  upstream.
- [ ] Стабильность `iid` при добавлении/удалении опциональных характеристик и
  сервисов.
- [ ] Недостающие типы аксессуаров/сервисов (например, замки `lock_mechanism`,
  клапаны, дополнительные характеристики энергии/батареи).
- [ ] Проверка нескольких контроллеров (iPhone + Mac + Apple TV), событий
  подписок, переподключений и долгоживущих TCP-соединений.
- [ ] mDNS/IPv6/несколько интерфейсов, если сеть станет сложнее.

## 5. Эксплуатация, надёжность и документация

- [x] README (установка, конфиг, storage, бэкап, init-скрипт, плагин, режимы,
  лимит 149, ограничения Discovery, формат кода/QR, Apple TV, кросс-сборка).
- [x] Перезагрузка роутера (проверено 2026-12-16): автозапуск `S99`,Discovery ждёт статусы `custom`/`zigbee` (~4 с после boot), мост поднимается сразу с 9 устройствами, `/accessories` отдаёт 10 аксессуаров, mDNS (`c#`, `sh=`) резолвится, homed-web показывает `Paired` и 9 устройств.
- [ ] Реконнект MQTT-брокера (перезапуск mosquitto не выполнялся), Siri/сцены после перезагрузки роутера — проверить на iPhone.
- [x] Логирование: управление из вкладки HomeKit (Disable/Enable logging через
  `<storage_dir>/logging_off`, Clear logs удаляет текущий и ротационные файлы),
  S99 перенаправляет вывод в `/dev/null` при выключенных логах; ротация 1 МиБ;
  уровень по умолчанию `homed_homekit=info,hap=info`.
- [x] Бэкап/восстановление: `homed-homekit-backup` (`backup`/`list`/`restore`)
  снимает `config.toml` и HAP storage в каталог-снимок в
  `/opt/etc/homed-homekit-backups/` (каталоги 0700, файлы 0600; BusyBox tar на
  роутере не умеет создавать архивы), делает pre-restore снимок и выставляет
  права 0700/0600 при восстановлении; перенос на другой роутер — восстановление
  с `HOMED_HOMEKIT_STORAGE_DIR`.
- [ ] Автоматизация сборки/релизов: скрипт кросс-сборки вместо ручного вызова
  docker, CI, проверка размера бинарника, версионирование.
- [ ] Тесты: unit-тесты на каждый новый тип/маппинг, тесты парсеров HOMEd,
  возможно интеграционный стенд с mock MQTT/HAP.
- [ ] Применять `normalize_homekit_name` также к именам из `[[device]]` и
  discovery-override (сейчас проверка действует только при веб-переименовании),
  чтобы `()` не всплывали в Home из конфига.
- [ ] Безопасность: не светить pairing-ключи/секреты, ограничить доступ к
  homed-web, не публиковать сервис наружу.

## Приоритеты

1. Проверка живучести после перезагрузки/реконнекта MQTT и Siri/сцены.
2. Динамический Discovery без рестарта и live-переименование через
   `ConfiguredName`.
3. Остальные типы (вентиляторы, увлажнители/осушители, очистители воздуха,
   `door`) и несколько мостов.
4. Эксплуатационная автоматизация (сборка/релизы, CI, расширенные тесты).
