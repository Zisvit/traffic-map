"""The map model of the curses interface.

The viewport, the land masks and the place data live here, so that the
rest of the interface only needs to ask the map what it shows.
"""

from __future__ import annotations

import logging
import operator
from pathlib import Path
from typing import Callable

from trafficmap.braille import Canvas
from trafficmap.config import Config
from trafficmap.geo import Geo
from trafficmap.places import (
    Place,
    load_cities,
    load_countries,
)
from trafficmap.projection import Viewport, unproject
from trafficmap.ui_const import (
    BORDER_MIN_ZOOM,
    BORDERS_NAME,
    CITIES_NAME,
    COUNTRIES_NAME,
    MAX_ZOOM,
    MIN_ZOOM,
    STATUS_ROWS,
    WORLD_SPAN,
)
from trafficmap.worldmap import (
    border_cells,
    coastline,
    load_geojson,
    load_land,
    rasterize,
)

log = logging.getLogger("trafficmap")


class _Map:
    """The map: the canvas, the land and the viewport.

    Args:
        cfg: The configuration of the program.
        cols: The width of the screen, in characters.
        rows: The height of the screen, in characters.
    """

    def __init__(self, cfg: Config, cols: int, rows: int) -> None:
        self._cfg = cfg
        #: The zoom factor: the span of the world is divided by it.
        self.zoom = MIN_ZOOM
        #: The place the view is centred on, or ``None`` to follow the
        #: anchor.  A zoom around a point of the screen moves it away
        #: from the anchor, and the map stays there.
        self.center: tuple[float, float] | None = None
        self.anchor: Geo | None = None
        self.cols = cols
        self.rows = rows
        self.map_height = max(1, rows - STATUS_ROWS)
        self.canvas = Canvas(cols * 2, self.map_height * 4)
        self._world: bytearray | None = None
        self._world_size = (0, 0)
        self._geojson: dict | None = None
        self._visible: bytearray | None = None
        self._visible_key: tuple[float, ...] | None = None
        self._coast: bytearray | None = None
        self._coast_key: tuple[float, ...] | None = None
        self._borders: dict[tuple[int, int], int] | None = None
        self._borders_key: tuple[float, ...] | None = None
        self._borders_geojson: dict | None = None
        self._countries: list[Place] | None = None
        self._cities: list[Place] | None = None

    def resize(self, cols: int, rows: int) -> None:
        """Take the size of a new screen.

        Args:
            cols: The width of the screen, in characters.
            rows: The height of the screen, in characters.
        """
        self.cols = cols
        self.rows = rows
        self.map_height = max(1, rows - STATUS_ROWS)
        self.canvas = Canvas(cols * 2, self.map_height * 4)
        self._invalidate()

    def _invalidate(self) -> None:
        """Forget the masks that were built for the old view."""
        self._visible = None
        self._visible_key = None
        self._coast = None
        self._coast_key = None
        self._borders = None
        self._borders_key = None

    def spans(self) -> tuple[float, float]:
        """Return the spans of the view at the current zoom.

        Returns:
            The span of the longitudes and the span of the latitudes,
            in degrees.
        """
        zoom = min(MAX_ZOOM, max(MIN_ZOOM, self.zoom))
        return (WORLD_SPAN[0] / zoom, WORLD_SPAN[1] / zoom)

    def viewport(self) -> Viewport:
        """Return the part of the world the canvas shows.

        The view follows the anchor when it has one, and it stays where
        a zoom around a point of the screen left it otherwise.  The
        centre never leaves the range of the latitudes: a view that
        hangs over the pole shows rows of nothing and cuts the other
        pole off.

        Returns:
            The viewport, centred on the anchor when the zoom did not
            move it.
        """
        lon_span, lat_span = self.spans()
        center_lat = 0.0
        center_lon = 0.0
        if self.center is not None:
            center_lat, center_lon = self.center
        else:
            anchor = self.anchor
            if anchor is not None and anchor.lat is not None and anchor.lon is not None:
                center_lat = anchor.lat
                center_lon = anchor.lon
        if center_lon < -180.0 or center_lon >= 180.0:
            center_lon = _normalize_lon(center_lon)
        return Viewport(
            width=self.canvas.width,
            height=self.canvas.height,
            center_lat=_clamp_lat(center_lat, lat_span),
            center_lon=center_lon,
            lon_span=lon_span,
            lat_span=lat_span,
        )

    def set_zoom(self, zoom: float) -> None:
        """Set the zoom factor, keeping the view where it is.

        A preset is a step of the zoom, not a jump home: the view stays
        on the place the wheel or the arrows left it on.  The key ``c``
        takes it back to the anchor, and the whole world follows the
        anchor again.

        Args:
            zoom: The zoom factor: the span of the world is divided by
                it.  A factor out of the limits is brought back into
                them.
        """
        self.zoom = min(MAX_ZOOM, max(MIN_ZOOM, zoom))
        if self.zoom <= MIN_ZOOM:
            # The whole world is on the screen: there is no place to
            # keep, and following the anchor is the honest state.
            self.center = None
        self._invalidate()

    def reset_zoom(self) -> None:
        """Show the whole world again, centred on the anchor."""
        self.set_zoom(MIN_ZOOM)

    def recenter(self) -> None:
        """Take the view back to the anchor, at the current zoom."""
        self.center = None
        self._invalidate()

    def pan(self, east: float, north: float) -> None:
        """Move the view by a fraction of its span.

        Args:
            east: How far to move the centre eastward, in spans of the
                view.  A negative number moves it west.
            north: How far to move the centre northward, in spans of
                the view.  A negative number moves it south.
        """
        if self.zoom <= MIN_ZOOM:
            # The whole world is on the screen already: there is no
            # place to move it to.
            return
        viewport = self.viewport()
        lon_span, lat_span = self.spans()
        center_lon = _normalize_lon(viewport.center_lon + east * lon_span)
        center_lat = _clamp_lat(viewport.center_lat + north * lat_span, lat_span)
        self.center = (center_lat, center_lon)
        self._invalidate()

    def zoom_by(self, factor: float, cursor: tuple[int, int] | None = None) -> None:
        """Zoom in or out, keeping the point under the cursor in place.

        The point of the world the cursor is on does not move on the
        screen: the view is moved around it, so that a wheel over a
        city zooms on that city and not on the middle of the screen.

        Args:
            factor: The factor the zoom is multiplied by: a factor
                greater than one zooms in.
            cursor: The dot of the canvas the zoom is centred on, or
                ``None`` for the middle of the map.

        Raises:
            ValueError: If the factor is not positive.
        """
        if factor <= 0:
            raise ValueError(f"zoom factor must be positive, got {factor}")
        new_zoom = min(MAX_ZOOM, max(MIN_ZOOM, self.zoom * factor))
        if new_zoom == self.zoom:
            return
        old = self.viewport()
        if cursor is None:
            cursor = (old.width // 2, old.height // 2)
        x = min(max(cursor[0], 0), old.width - 1)
        y = min(max(cursor[1], 0), old.height - 1)
        lat, lon = unproject(x, y, old)
        self.zoom = new_zoom
        lon_span, lat_span = self.spans()
        if new_zoom <= MIN_ZOOM:
            # The whole world is visible: the place of the cursor has
            # no meaning any more, and the anchor is the centre again.
            self.center = None
        else:
            # The point of the world stays under the cursor: its place
            # on the screen is the one of the old view, and the centre
            # moves by what the new span puts between the cursor and
            # the middle.
            center_lon = _normalize_lon(lon - (x / (old.width - 1) - 0.5) * lon_span)
            center_lat = lat - (0.5 - y / (old.height - 1)) * lat_span
            self.center = (center_lat, center_lon)
        self._invalidate()

    def land_mask(self) -> bytearray:
        """Return the land of the visible part of the world.

        The whole world is rasterized once and cached on disk, and the
        view of the whole world is taken out of that raster.  A zoomed
        view is rasterized again from the polygons, at the resolution
        of the canvas: the coast of a zoomed map is as sharp as the
        dots allow, and it does not show the blocks of the world raster
        enlarged.

        The land is always taken in the frame of the viewport: the
        peers, the comets and the anchor are placed in that same frame,
        and the land has to be there too.

        Returns:
            One byte per dot of the canvas: ``1`` for land, ``0`` for
            water.
        """
        viewport = self.viewport()
        key = (
            float(self.canvas.width),
            float(self.canvas.height),
            round(viewport.lon_span, 9),
            round(viewport.lat_span, 9),
            round(viewport.center_lat, 6),
            round(viewport.center_lon, 6),
        )
        if self._visible is not None and self._visible_key == key:
            return self._visible
        if viewport.lon_span >= WORLD_SPAN[0] and viewport.lat_span >= WORLD_SPAN[1]:
            visible = self._world_mask()
            if not _shows_the_whole_world(viewport):
                visible = _sample_mask(visible, viewport)
        else:
            visible = self._zoom_mask(viewport)
        self._visible = visible
        self._visible_key = key
        return visible

    def coastline_mask(self) -> bytearray:
        """Return the coast of the visible part of the world.

        The coast is derived from the filled land mask and cached for
        the same view: it changes only when the view changes, not on
        every frame.

        Returns:
            One byte per dot of the canvas: ``1`` on the coast, ``0``
            elsewhere.
        """
        viewport = self.viewport()
        key = (
            float(self.canvas.width),
            float(self.canvas.height),
            round(viewport.lon_span, 9),
            round(viewport.lat_span, 9),
            round(viewport.center_lat, 6),
            round(viewport.center_lon, 6),
        )
        if self._coast is not None and self._coast_key == key:
            return self._coast
        self._coast = coastline(self.land_mask(), self.canvas.width, self.canvas.height)
        self._coast_key = key
        return self._coast

    def borders(self) -> dict[tuple[int, int], int]:
        """Return the country borders of the visible part of the world.

        The borders are drawn only when the map is zoomed in: on the
        whole world they would thicken the coastlines without adding a
        country that the land does not already show.  The file is the
        ``borders.geojson`` next to the land polygons; a map without it
        simply has no borders.

        Returns:
            The direction code of every character cell a border touches,
            by ``(line, column)``.
        """
        if self.zoom < BORDER_MIN_ZOOM:
            return {}
        viewport = self.viewport()
        key = (
            float(self.canvas.width),
            float(self.canvas.height),
            round(viewport.lon_span, 9),
            round(viewport.lat_span, 9),
            round(viewport.center_lat, 6),
            round(viewport.center_lon, 6),
        )
        if self._borders is not None and self._borders_key == key:
            return self._borders
        path = self._cfg.land_geojson.with_name(BORDERS_NAME)
        if not path.exists():
            self._borders = {}
            self._borders_key = key
            return self._borders
        try:
            if self._borders_geojson is None:
                self._borders_geojson = load_geojson(path)
            self._borders = border_cells(self._borders_geojson, viewport)
        except (OSError, ValueError) as exc:
            log.debug("cannot read the country borders %s: %s", path, exc)
            self._borders = {}
        self._borders_key = key
        return self._borders

    def places(self) -> tuple[list[Place], list[Place]]:
        """Return the countries and the cities of the map.

        The two files are optional and are read once: a map without
        them simply has no place labels.  A file that cannot be read is
        not a reason to stop either; the traffic is still drawn.

        Returns:
            The countries and the cities, in the order of their files.
        """
        if self._countries is None:
            self._countries = _load_places(
                self._cfg.land_geojson.with_name(COUNTRIES_NAME), load_countries
            )
        if self._cities is None:
            self._cities = _load_places(
                self._cfg.land_geojson.with_name(CITIES_NAME), load_cities
            )
        return self._countries, self._cities

    def _zoom_mask(self, viewport: Viewport) -> bytearray:
        """Return the land of a zoomed view, drawn from the polygons.

        Args:
            viewport: The part of the world the canvas shows.

        Returns:
            One byte per dot of the canvas: ``1`` for land, ``0`` for
            water.
        """
        if self._geojson is None:
            self._geojson = load_geojson(self._cfg.land_geojson)
        return rasterize(self._geojson, self.canvas.width, self.canvas.height, viewport)

    def _world_mask(self) -> bytearray:
        """Return the raster of the whole world, in the size of the canvas."""
        size = (self.canvas.width, self.canvas.height)
        if self._world is None or self._world_size != size:
            self._world = load_land(
                self._cfg.cache_dir, self._cfg.land_geojson, size[0], size[1]
            )
            self._world_size = size
        return self._world


def _load_places(path: Path, loader: Callable[[Path], list[Place]]) -> list[Place]:
    """Read a place file, or return nothing when it is unusable.

    Args:
        path: Path of the GeoJSON file.
        loader: The function that parses the file.

    Returns:
        The places, or an empty list when the file is missing or broken.
    """
    if not path.exists():
        return []
    try:
        return loader(path)
    except (OSError, ValueError, TypeError) as exc:
        log.debug("cannot read the places %s: %s", path, exc)
        return []


def _normalize_lon(lon: float) -> float:
    """Wrap a longitude into the range ``[-180, 180)``.

    Args:
        lon: The longitude in degrees.

    Returns:
        The same meridian, in the range the projection expects.
    """
    return (lon + 180.0) % 360.0 - 180.0


def _clamp_lat(center_lat: float, lat_span: float) -> float:
    """Keep the centre of the view inside the range of the latitudes.

    The latitudes stop at ninety degrees: a view that is centred higher
    than that shows rows of nothing at the top and cuts the south pole
    off.  The centre is moved to the closest place where the whole span
    of the view fits in the world.  The anchor stays inside the view,
    because it is a place of the world itself.

    Args:
        center_lat: The latitude the view is centred on.
        lat_span: The span of the view, in degrees.

    Returns:
        The latitude of the centre of the view.
    """
    half = lat_span / 2
    return max(-90.0 + half, min(90.0 - half, center_lat))


def _shows_the_whole_world(viewport: Viewport) -> bool:
    """Tell whether the viewport is the one of the whole world.

    The raster of the world is the picture of the world in the frame
    of the world: the viewport that is centred on the Greenwich
    meridian and that spans the whole world is that frame, dot for
    dot.  Every other viewport has to take the land it shows out of
    the raster, or the land would be painted in the wrong place.

    Args:
        viewport: The part of the world the canvas shows.

    Returns:
        ``True`` when the raster of the world is the visible part.
    """
    return (
        viewport.lon_span >= 360.0
        and viewport.lat_span >= 180.0
        and viewport.center_lon == 0.0
        and viewport.center_lat == 0.0
    )


def _sample_mask(world: bytearray, viewport: Viewport) -> bytearray:
    """Take the visible part of the world out of its raster.

    The dots of the canvas are mapped back onto the raster of the
    world, one axis at a time, and the value of the dot is copied.  The
    lookups of the two axes are made once, so that the copy is a
    simple walk over the rows.

    Args:
        world: The raster of the whole world, one byte per dot.
        viewport: The part of the world the canvas shows.

    Returns:
        One byte per dot of the canvas: ``1`` for land, ``0`` for water.
    """
    width = viewport.width
    height = viewport.height
    x_map: list[int] = []
    for x in range(width):
        lon = unproject(x, 0, viewport)[1]
        lon = (lon + 180.0) % 360.0 - 180.0
        index = int((lon + 180.0) / 360.0 * (width - 1) + 0.5)
        x_map.append(min(max(index, 0), width - 1))
    y_map: list[int] = []
    for y in range(height):
        lat = unproject(0, y, viewport)[0]
        index = int((90.0 - lat) / 180.0 * (height - 1) + 0.5)
        y_map.append(min(max(index, 0), height - 1))

    picker = operator.itemgetter(*x_map)
    visible = bytearray(width * height)
    for y in range(height):
        base = y_map[y] * width
        visible[y * width : (y + 1) * width] = bytes(picker(world[base : base + width]))
    return visible
