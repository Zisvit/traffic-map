from __future__ import annotations

#: Smallest terminal the map is drawn on.
MIN_COLS = 80
MIN_ROWS = 24

#: Size of the terminal the snapshot pretends to be drawn on.
SNAPSHOT_COLS = 80
SNAPSHOT_ROWS = 24

#: Number of lines of the status bar.
STATUS_ROWS = 3

#: Number of lines of the panel of the busiest flows.
TOP_PANEL_ROWS = 8

#: Width of the panel of the busiest flows.
TOP_PANEL_COLUMNS = 30

#: Width of the panel of the keys.
HELP_PANEL_COLUMNS = 46

#: The keys the panel of the keys shows.
HELP_LINES = (
    " keys",
    " q  quit            space  pause the map",
    " t  busiest flows   l  place labels",
    " 1 2 3  zoom        + -  finer zoom",
    " ← → ↑ ↓  pan       c  centre on me",
    " f  filter a process 0  whole world",
    " ?  this help       esc  clears the filter",
)

#: The name of the country borders next to the land polygons.
BORDERS_NAME = "borders.geojson"

#: The name of the country labels next to the land polygons.
COUNTRIES_NAME = "countries.geojson"

#: The name of the city labels next to the land polygons.
CITIES_NAME = "cities.geojson"

#: The zoom at which the borders of the countries are drawn over the
#: land.  The whole world is already legible without them, and at the
#: first steps the borders would only thicken the coastlines.
BORDER_MIN_ZOOM = 2.0

#: The smallest zoom factor: the whole world.
MIN_ZOOM = 1.0

#: The greatest zoom factor: a span of three degrees of longitude, some
#: three hundred kilometres, where the scatter of a city is seen.
MAX_ZOOM = 120.0

#: The zoom factor of the preset keys ``1``, ``2`` and ``3``: the span
#: of the world is divided by it.
ZOOM_PRESETS: dict[int, float] = {
    1: 1.0,
    2: 3.0,
    3: 12.0,
}

#: The factor one step of the zoom keys and of the wheel changes.
ZOOM_STEP = 1.25

#: The part of the view an arrow key moves, as a fraction of its span.
PAN_FRACTION = 0.25

#: The span of the world at the first zoom level.
WORLD_SPAN: tuple[float, float] = (360.0, 180.0)

#: The arrows of the edge markers, by octant of the screen: east first,
#: then clockwise.
_EDGE_ARROWS = ("→", "↘", "↓", "↙", "←", "↖", "↑", "↗")

#: The first delay between two polls after a failure of the collector,
#: in seconds.
RETRY_FIRST = 1.0

#: The step between two delays after a failure of the collector, in
#: seconds.
RETRY_STEP = 1.0

#: The greatest delay between two polls after a failure of the
#: collector, in seconds.
RETRY_MAX = 5.0

#: Seconds without packets after which the rate of the packets is
#: forgotten.
PACKET_RATE_TTL = 2.0

#: The units of the rates, in bytes per second.
_RATE_UNITS = (
    ("KB", 1_000.0),
    ("MB", 1_000.0**2),
    ("GB", 1_000.0**3),
    ("TB", 1_000.0**4),
)
