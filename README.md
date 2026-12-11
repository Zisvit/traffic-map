# traffic-map

`traffic-map` (`tmap`) рисует сетевой трафик вашей машины на карте прямо в терминале: кто куда ходит, с какой скоростью, из какой страны и по какому процессу. Проект полезен, когда хочется быстро увидеть "что у меня сейчас в сети" без тяжёлого GUI.

![Карта мира с трафиком](docs/images/world.png)

## Что умеет

- **Живая карта в терминале.** Braille/ASCII-рендеринг карты, потоки, подписи, панели и статус-бар.
- **Два режима захвата.** `pcap` (через tshark, видны TCP/UDP/IPv6, короткие соединения, `pkt/s`) или `ss` fallback (без root, но с ограничениями).
- **GeoIP + карта мира.** DB-IP Lite (city/asn) и Natural Earth (`land/borders/countries/cities`) через `make assets`.
- **Интерактивный просмотр.** Зум, панорамирование, фильтр по процессу, панели busiest flows/help, pause.
- **Режимы без TUI.** `--dump` пишет потоки JSONL в файл; `--snapshot` снимает текстовый кадр карты.
- **Два стека.** Основной Python (`tmap`), плюс экспериментальный Rust TUI в `rust/trafficmap-tui` (phase 2).

## Быстрый старт (Python)

```bash
git clone https://github.com/Zisvit/traffic-map.git
cd traffic-map
make venv
make assets          # GeoIP + карта (нужен интернет)

# Python package не установлен в venv как editable; запускайте так:
PYTHONPATH=src ./.venv/bin/python -m trafficmap --ascii --capture ss
```

Установить как команду `tmap`:

```bash
python3 -m venv .venv
. .venv/bin/activate
pip install -e .
make assets
tmap --capture ss
```

## Захват трафика

| Режим | Команда | Что видно | Права |
|---|---|---|---|
| `pcap` (по умолчанию) | `tmap --capture pcap` | пакеты TCP/UDP/IPv6, короткие соединения, искры, `pkt/s` | root или capabilities на `dumpcap` |
| `ss` | `tmap --capture ss` | сокеты/объём TCP, без UDP-объёма | обычный пользователь (часть сокетов может быть скрыта) |

Полезные опции: `--iface <name>`, `--verbose` (лог в stderr, не ломает экран), `--version`.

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

Статус-бар показывает скорости `↑/↓`, flows/peers/local/unknown, топ потоков, состояние capture, anchor/zoom/filter/paused.

## Режимы без терминала

```bash
# JSONL дамп потоков
PYTHONPATH=src ./.venv/bin/python -m trafficmap --dump /tmp/flows.jsonl --capture ss

# Текстовый снимок карты
PYTHONPATH=src ./.venv/bin/python -m trafficmap --snapshot /tmp/frame.txt --frames 30 --capture ss
```

## Ассеты и конфиг

- Ассеты: `assets/` (или `~/.local/share/trafficmap/`) — `dbip-city.mmdb`, `dbip-asn.mmdb`, `land.geojson`, `borders.geojson`, `countries.geojson`, `cities.geojson`.
- Конфиг: `~/.config/trafficmap/config`.
- Логи/диагностика: `--verbose`.

## Rust TUI (экспериментально)

```bash
cd rust
cargo run -p trafficmap-tui --bin tmap-tui
```

CLI-дамп:

```bash
cargo run -p trafficmap-cli -- --help
```

## Структура

```text
.
├── src/trafficmap/          # Python: collector/geo/render/ui/dump/config
├── rust/                    # Rust workspace: trafficmap-core/cli/tui
├── docs/                    # usage, performance, specs/plans
├── scripts/                 # fetch_assets, benchmark, parity
├── tests/                   # pytest
├── trafficmap.service       # systemd unit
└── trafficmap-dump.service
```

## Проверка

```bash
make test
make lint
```

## Ограничения

- Для `pcap` нужны права на захват (`root` или `setcap` на `dumpcap`).
- В режиме `ss` видимость ограничена сокетами/правами пользователя и не показывает пакетную картину полностью.
- GeoIP зависит от локальных баз/ассетов.

## Лицензия

MIT — см. [LICENSE](LICENSE).
