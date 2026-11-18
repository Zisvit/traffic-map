"""Collector plumbing of the curses interface.

A collector is built here and polled in a thread of its own: the
interface only reads the samples that the thread puts into a queue.  A
collector that fails does not kill the thread, and a capture that needs
privileges the user did not give falls back to the sockets.
"""

from __future__ import annotations

import logging
import os
import queue
import threading
import time
from dataclasses import dataclass, field
from typing import Callable

from trafficmap.collector_mock import MockCollector
from trafficmap.collector_pcap import Burst, PcapCollector
from trafficmap.collector_ss import SocketRow, SsCollector
from trafficmap.config import Config
from trafficmap.flows import Flow, FlowEvent, FlowTable, Stats
from trafficmap.ui_const import (
    PACKET_RATE_TTL,
    RETRY_FIRST,
    RETRY_MAX,
    RETRY_STEP,
)

log = logging.getLogger(__name__)


@dataclass(frozen=True, slots=True)
class _Sample:
    """One poll of the collector, as the interface receives it.

    Attributes:
        events: The events of the poll: the flows that appeared, that
            carried traffic or that went away.
        flows: The flows that are on the map.
        stats: The statistics of the whole machine.
        now: The moment of the poll, in seconds.
        bursts: The bursts of the packets, by peer.  They are empty
            when the collector does not read the packets.
    """

    events: list[FlowEvent]
    flows: list[Flow]
    stats: Stats
    now: float
    bursts: list[Burst] = field(default_factory=list)


def _is_root() -> bool:
    """Tell whether the program runs as root."""
    geteuid = getattr(os, "geteuid", None)
    if geteuid is None:
        return False
    return geteuid() == 0


def _clock_of(collector: object) -> Callable[[], float]:
    """Return the clock of a collector.

    A collector that replays a recording has its own clock: the time
    of the tick it is at.  Every other collector is read in real time.

    Args:
        collector: The collector.

    Returns:
        A function that gives the time, in seconds.
    """
    if getattr(collector, "current_time", None) is not None:
        return lambda: collector.current_time  # type: ignore[attr-defined]
    return time.monotonic


class _ProcessLookup:
    """The processes of the machine, by the port of their socket.

    The packets of a capture do not know the process that sent them:
    the table of the sockets of the machine does.  The table is read
    at most once a second, because ``ss`` is not cheap.

    Args:
        collector: The collector that reads the sockets.
        interval: The smallest time between two reads of the table, in
            seconds.
    """

    def __init__(
        self, collector: SsCollector | None = None, interval: float = 1.0
    ) -> None:
        self._collector = collector if collector is not None else SsCollector()
        self._interval = interval
        self._ports: dict[int, tuple[int | None, str | None]] = {}
        self._read_at: float | None = None

    def __call__(self) -> dict[int, tuple[int | None, str | None]]:
        """Return the processes of the machine, by port.

        Returns:
            The table of the processes, ``{port: (pid, name)}``.  The
            last table is kept when the sockets cannot be read.
        """
        now = time.monotonic()
        if self._read_at is not None and now - self._read_at < self._interval:
            return self._ports
        self._read_at = now
        try:
            rows = self._collector.poll()
        except RuntimeError as exc:
            log.debug("cannot read the sockets: %s", exc)
            return self._ports
        ports: dict[int, tuple[int | None, str | None]] = {}
        for row in rows:
            ports[row.local[1]] = (row.pid, row.process)
        self._ports = ports
        return ports


class _FallbackCollector:
    """The packets of the network when they can be read, the sockets otherwise.

    The reading of the packets needs privileges that the user may not
    have given to the program.  The map is worth showing anyway: the
    sockets of the machine are read instead, and the status bar says
    that the packets are not tracked, so that the user knows what the
    map shows.

    Args:
        primary: The collector of the packets, or ``None`` when it
            could not even be built.
        fallback: The collector of the sockets.
        warning: The message of the failure of the capture, when it is
            already known.
    """

    #: The words that tell the user that the capture is broken.
    error_label = "capture error"

    def __init__(
        self,
        primary: object | None,
        fallback: object,
        warning: str | None = None,
    ) -> None:
        self._primary = primary
        self._fallback = fallback
        self._warning = warning
        self._switched = primary is None

    @property
    def warning(self) -> str | None:
        """The message that stays on the screen while the sockets are read."""
        return self._warning

    @property
    def sockets_only(self) -> bool:
        """Whether the collector reads the sockets, and only them.

        Returns:
            ``True`` when the packets are not read: the sockets of the
            machine are read instead, and without root they are only
            the sockets of the user.
        """
        return self._switched

    def poll(self) -> list[SocketRow]:
        """Read the traffic of the machine.

        Returns:
            The sockets that carry a flow.  The packets are read when
            they can be, the sockets when they cannot.
        """
        if not self._switched:
            try:
                return self._primary.poll()  # type: ignore[attr-defined]
            except RuntimeError as exc:
                # The capture is not allowed: the sockets are read
                # instead, and the map keeps working.
                self._switched = True
                self._warning = f"{exc} (sockets only)"
                log.info("cannot read the packets: %s", exc)
        return self._fallback.poll()  # type: ignore[attr-defined]

    def drain_bursts(self) -> list[Burst]:
        """Return the bursts of the packets, when there are any.

        Returns:
            The bursts of the packets since the last poll.  The list is
            empty when the packets are not read.
        """
        if self._switched:
            return []
        drain = getattr(self._primary, "drain_bursts", None)
        if drain is None:
            return []
        try:
            return list(drain())
        except Exception as exc:  # noqa: BLE001 - the map must survive
            log.debug("cannot read the bursts: %s", exc)
            return []

    def close(self) -> None:
        """Stop the collector that is read, and the one that is not."""
        for collector in (self._primary, self._fallback):
            close = getattr(collector, "close", None)
            if close is not None:
                close()


def make_collector(cfg: Config) -> SsCollector | PcapCollector | MockCollector:
    """Build the collector of the program.

    Args:
        cfg: The configuration of the program.

    Returns:
        The mock collector when the configuration names a recording,
        the collector of the packets when the configuration asks for
        the packets, the collector of ``ss`` otherwise.  A capture
        that cannot start does not stop the program: the sockets are
        read instead, and the status bar shows what is broken.

    Raises:
        FileNotFoundError: If the recording does not exist.
        OSError: If the recording cannot be read.
    """
    if cfg.mock is not None:
        return MockCollector(cfg.mock)
    if cfg.capture == "pcap":
        try:
            capture: object | None = PcapCollector(
                interface=cfg.iface, process_lookup=_ProcessLookup()
            )
            warning: str | None = None
        except RuntimeError as exc:
            log.info("cannot start the capture: %s", exc)
            capture = None
            warning = f"{exc} (sockets only)"
        return _FallbackCollector(capture, SsCollector(), warning)
    return SsCollector()


class _CollectorThread(threading.Thread):
    """Poll the sockets and hand the events to the interface.

    The thread owns the table of the flows: the interface never reads
    it, it only takes the events out of the queue.

    A collector that fails does not kill the thread: the error is
    remembered and shown in the status bar, and the poll is tried
    again with a growing delay, from :data:`RETRY_FIRST` to
    :data:`RETRY_MAX` seconds.  The delay goes back to
    :data:`RETRY_FIRST` after a poll that worked.  The flows that were
    collected stay on the screen all the time.

    Args:
        collector: The collector that reads the sockets.
        table: The table of the flows.
        out: The queue the events are put into.
        poll_ms: The length of a poll, in milliseconds.
        stop: The event that asks the thread to stop.
        wait: The function that waits between two polls.  The wait of
            the stop event is used when it is missing.  The tests give
            their own, to keep the pace of the thread.
    """

    def __init__(
        self,
        collector: object,
        table: FlowTable,
        out: "queue.Queue[_Sample]",
        poll_ms: int,
        stop: threading.Event,
        wait: Callable[[float], bool] | None = None,
    ) -> None:
        super().__init__(name="trafficmap-collector", daemon=True)
        self._collector = collector
        self._table = table
        self._out = out
        self._interval = poll_ms / 1000.0
        self._stop = stop
        self._clock = _clock_of(collector)
        self._wait = wait if wait is not None else stop.wait
        self._error: str | None = None
        self._error_lock = threading.Lock()

    @property
    def error(self) -> str | None:
        """The message of the last failure of the collector.

        The message is ``None`` when the last poll worked.
        """
        with self._error_lock:
            return self._error

    @property
    def error_label(self) -> str:
        """The words that tell the user what is broken.

        They are ``"capture error"`` when the collector reads the
        packets, and ``"collector error"`` otherwise.
        """
        return getattr(self._collector, "error_label", "collector error")

    @property
    def sockets_only(self) -> bool:
        """Whether the collector reads the sockets, and only them.

        Returns:
            ``True`` when the collector does not read the packets: what
            it sees is the sockets of the machine.
        """
        return bool(getattr(self._collector, "sockets_only", False))

    def _set_error(self, message: str | None) -> None:
        """Remember the message of the last failure of the collector.

        Args:
            message: The message of the failure, or ``None`` when the
                last poll worked.
        """
        with self._error_lock:
            self._error = message

    def run(self) -> None:
        """Poll the sockets until the program stops."""
        previous: float | None = None
        retry = RETRY_FIRST
        while not self._stop.is_set():
            now = self._clock()
            collector = self._collector
            try:
                rows: list[SocketRow] = collector.poll()  # type: ignore[attr-defined]
                bursts = _drain_bursts(collector)
            except Exception as exc:  # noqa: BLE001 - the map must survive
                # The collector is down: the error is shown in the
                # status bar and the poll is tried again, later and
                # later.  The message is logged at the info level: a
                # warning would be written on the screen of the
                # terminal, in the middle of the map.
                log.info("cannot read the sockets: %s", exc)
                self._set_error(_error_text(exc))
                self._wait(retry)
                retry = min(retry + RETRY_STEP, RETRY_MAX)
                continue
            # A collector that works may still have something to say:
            # the capture of the packets falls back to the sockets
            # when it is not allowed, and the message stays on the
            # screen.
            self._set_error(getattr(collector, "warning", None))
            retry = RETRY_FIRST
            if previous is None or now != previous:
                events = self._table.update(rows, now)
                previous = now
                self._out.put(
                    _Sample(
                        events=events,
                        flows=self._table.flows(),
                        stats=self._table.stats(),
                        now=now,
                        bursts=bursts,
                    )
                )
            self._wait(self._interval)


def _drain_bursts(collector: object) -> list[Burst]:
    """Take the bursts of the packets of a collector, if it has any.

    Args:
        collector: The collector that reads the sockets.

    Returns:
        The bursts of the packets of the last poll.  The list is empty
        for the collectors that do not read the packets.
    """
    drain = getattr(collector, "drain_bursts", None)
    if drain is None:
        return []
    try:
        return list(drain())
    except Exception as exc:  # noqa: BLE001 - the map must survive
        log.debug("cannot read the bursts: %s", exc)
        return []


def _error_text(exc: BaseException) -> str:
    """Return the text of a failure of the collector.

    Args:
        exc: The failure.

    Returns:
        The message of the failure, or the name of its class when the
        failure has no message of its own.
    """
    return str(exc) or type(exc).__name__
