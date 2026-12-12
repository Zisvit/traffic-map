# traffic-map

`traffic-map` (`tmap`) рисует сетевой трафик вашей машины на карте прямо в терминале: кто куда ходит, с какой скоростью, из какой страны и по какому процессу. Проект полезен, когда хочется быстро увидеть "что у меня сейчас в сети" без тяжёлого GUI.

![Карта мира с трафиком](docs/images/world.png)

> **Основная версия теперь Rust.** Python-реализация сохранена в `src/trafficmap/` как legacy.

## Что умеет

- **Живая карта в терминале.** Braille/ASCII-рендеринг карты, потоки, подписи, панели и статус-бар.
- **Два режима захвата.** `pcap` (через tshark/dumpcap, видны TCP/UDP/IPv6, короткие соединения, `pkt/s`) или `ss` fallback (без root, но с ограничениями).
- **GeoIP + карта мира.** DB-IP Lite (city/asn) и Natural Earth (`land/borders/countries/cities`).
- **Интерактивный просмотр.** Зум, панорамирование, фильтр по процессу, панели busiest flows/help, pause.
- **Режимы без TUI.** дамп потоков JSONL и текстовый snapshot.
- **Rust workspace.** `tmap-tui` (TUI), `tmap-dump` (CLI dump), `tmap-bench` (benchmark), core/geo/io crates.

## Быстрый старт (Rust, основной)

```bash
git clone https://github.com/Zisvit/traffic-map.git
cd traffic-map

# сборка
cargo build --release

# TUI
cargo run -p tmap-tui --bin tmap-tui

# или готовые бинарники после сборки
./target/release/tmap-tui
```

CLI-дамп:

```bash
cargo run -p tmap-dump -- --help
```

Бенчмарк:

```bash
cargo run -p tmap-bench -- --help
```

## Захват трафика

| Режим | Что видно | Права |
|---|---|---|
| `pcap` | пакеты TCP/UDP/IPv6, короткие соединения, искры, `pkt/s` | root или capabilities на `dumpcap` |
| `ss` | сокеты/объём TCP, без UDP-объёма | обычный пользователь (часть сокетов может быть скрыта) |

Полезные опции (см. `--help` у бинарника): `--capture`, `--iface`, `--verbose`, `--dump`, `--snapshot`.

## Управление в TUI

| Клавиша | Действие |
|---|---|
| `q` | выход |
| `?` | помощь |
| `t` | панель самых активных потоков |
| `l` | подписи стран/городов |
| `f` | фильтр по имени процесса (`Enter` применить, `Esc` отменить) |
| `Space` | пауза |
| `1/2/3/0` | масштаб мира/континента/страны/сброс |
| `+/-` или колесо | зум |
| стрелки | сдвиг карты |
| `c` | центр на точку «я» |

## Ассеты и конфиг

- Ассеты: `assets/` (или `~/.local/share/trafficmap/`) — `dbip-city.mmdb`, `dbip-asn.mmdb`, `land.geojson`, `borders.geojson`, `countries.geojson`, `cities.geojson`.
- Получить ассеты (скрипт из репозитория): `make assets` (нужен интернет; Python-скрипты в `scripts/`).
- Конфиг: `~/.config/trafficmap/config`.
- Логи/диагностика: `--verbose`.

## Структура

```text
.
├── Cargo.toml              # Rust workspace (основной)
├── rust/
│   ├── tmap-core/          # модель, braille, projection, worldmap, flows
│   ├── tmap-geo/           # GeoIP/ASN/public IP
│   ├── tmap-io/            # pcap/ss/mock collectors
│   ├── tmap-tui/           # терминальный UI (tmap-tui)
│   ├── tmap-dump/          # CLI дамп (tmap-dump)
│   ├── tmap-bench/         # benchmark
│   └── testdata/           # fixtures/golden
├── src/trafficmap/         # legacy Python-реализация
├── scripts/                # загрузка ассетов
├── assets/                 # локальные geo-ассеты (gitignored)
└── docs/                   # скриншоты/usage
```

## Проверка

```bash
cargo test
```

## Legacy Python

Python-версия сохранена для справки:

```bash
make venv
make assets
PYTHONPATH=src ./.venv/bin/python -m trafficmap --ascii --capture ss
```

## Лицензия

MIT
