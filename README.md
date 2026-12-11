# tmap — traffic-map

Живая карта сетевого трафика вашей машины прямо в терминале. Без браузера, без веб-сервера, без облака: всё считается локально из пакетов и сокетов.

> Braille-карта мира + ваши соединения как дуги больших кругов. Зелёное — исходящий трафик, голубое — входящий.

## Что показывает

- **Карта мира** (Natural Earth 110m) в Braille-графике (или ASCII fallback).
- **Точка «я»** (локальная/внешняя геопозиция) и удалённые пиры.
- **Кометы трафика** по дугам больших кругов: направление = исходящий/входящий.
- **Искры пакетов** у пиров (видны даже UDP и короткие соединения).
- **Статистика внизу**: ↑/↓ скорость, потоки, пиры, пакеты/с, страны, топ-процессы.
- **GeoIP/ASN** (DB-IP Lite), границы/названия стран, города.

## Быстрый старт

```bash
cd ~/Projects/traffic-map
make venv      # .venv + editable install
make assets    # GeoIP DB-IP Lite + land/borders/countries/cities
./venv/bin/tmap
```

Без прав на захват пакетов можно запустить режим сокетов:

```bash
./venv/bin/tmap --capture ss
```

## Требования

- **Linux**
- **Python >= 3.11**
- **tshark** (Wireshark) для режима `--capture pcap` (по умолчанию): `sudo apt install tshark`
- **Права на захват**: root или одноразовый `setcap` на `dumpcap` (см. ниже)
- **ss** (`iproute2`) для fallback/режима без прав
- **~130 МБ GeoIP-данных** (`make assets`)
- Терминал с Braille-глифами (U+2800); иначе `--ascii`

## Установка

```bash
make venv
make assets
```

`make assets` скачивает в `assets/`:

| Файл | ~Размер | Назначение | Лицензия |
|---|---:|---|---|
| `dbip-city-lite.mmdb` | 121 MiB | DB-IP Lite City (страна/город/координаты) | CC BY 4.0 |
| `dbip-asn-lite.mmdb` | 9 MiB | DB-IP Lite ASN | CC BY 4.0 |
| `land.geojson` | 135 KB | Natural Earth 110m land | public domain |
| `borders.geojson` | 333 KB | Natural Earth 110m borders | public domain |
| `countries.geojson` | 820 KB | Natural Earth 110m countries/labels | public domain |
| `cities.geojson` | 3.2 MiB | Natural Earth 50m populated places | public domain |

> Важно: устанавливайте в editable-режиме (`make venv` / `pip install -e '.[dev]'`). Обычный `pip install .` ломает пути к `assets/` по умолчанию.

## Захват трафика

Режим по умолчанию — `pcap` (tshark). Варианты прав:

```bash
# одноразово дать dumpcap права на захват
sudo setcap cap_net_raw,cap_net_admin=eip $(which dumpcap)

# или запускать от root
sudo ./venv/bin/tmap
```

Fallback без захвата пакетов:

```bash
./venv/bin/tmap --capture ss
```

## Запуск / опции

```bash
./venv/bin/tmap [OPTIONS]
```

Полезные опции (см. `tmap --help` и [docs/usage.md](docs/usage.md)):

| Опция | Назначение |
|---|---|
| `--ascii` | ASCII-рендер вместо Braille |
| `--capture pcap|ss` | Источник данных (пакеты / сокеты) |
| `--city-db/--asn-db/--land-geojson` | Явные пути к ассетам |
| `--config` | Конфиг TOML |

## Управление

- `q` — выход
- `?` — help

(Подробности в [docs/usage.md](docs/usage.md).)

## Makefile

| Цель | Действие |
|---|---|
| `make venv` | создать `.venv` и установить пакет (editable) |
| `make assets` | скачать GeoIP/карты/границы/подписи |
| `make test` | pytest |
| `make lint` | compileall |

## Структура

```text
assets/      # GeoIP/GeoJSON (скачиваются)
docs/        # usage notes
rust/        # экспериментальная Rust-часть
scripts/     # загрузка ассетов и утилиты
src/trafficmap/  # основной Python-пакет
tests/
```

## Диагностика

- Нет Braille-шрифта → `--ascii`.
- `city database not found` → выполните `make assets` или передайте `--city-db`.
- Нет пакетов/прав → используйте `--capture ss` или настройте `setcap` для `dumpcap`.

## Лицензия

MIT (см. [LICENSE](LICENSE)). Данные GeoIP/Natural Earth — по лицензиям источников (см. таблицу выше).
