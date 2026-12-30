"""Move the clock and the ports of the local models of any Python program that starts with this folder in its path (see `tests/support_expected.py`)."""
import datetime
import os
import socket
import sys
import time

_real = {name: getattr(time, name) for name in ("time", "localtime", "gmtime", "strftime", "ctime")}
_date, _datetime = datetime.date, datetime.datetime


def _shift() -> float:
    return float(os.environ.get("CHORASTRA_CLOCK_SHIFT") or 0)


stopped = None            # the moment that a test keeps for itself


def _now() -> float:
    return float(stopped) if stopped else _real["time"]() + _shift()


class _Kept(type):
    """`isinstance` still accepts the dates that the standard library makes."""
    def __instancecheck__(cls, value):
        return isinstance(value, cls.__mro__[1])

    def __subclasscheck__(cls, other):
        return issubclass(other, cls.__mro__[1])


class Moment(_datetime, metaclass=_Kept):
    @classmethod
    def now(cls, tz=None):
        return cls.fromtimestamp(_now(), tz)

    @classmethod
    def utcnow(cls):
        return cls.fromtimestamp(_now(), datetime.timezone.utc).replace(tzinfo=None)

    @classmethod
    def today(cls):
        return cls.now()


class Day(_date, metaclass=_Kept):
    @classmethod
    def today(cls):
        return cls.fromtimestamp(_now())


if os.environ.get("CHORASTRA_CLOCK_SHIFT"):
    time.time = _now
    time.time_ns = lambda: int(_now() * 1e9)
    time.localtime = lambda at=None: _real["localtime"](_now() if at is None else at)
    time.gmtime = lambda at=None: _real["gmtime"](_now() if at is None else at)
    time.strftime = lambda shape, at=None: _real["strftime"](shape, time.localtime() if at is None else at)
    time.ctime = lambda at=None: _real["ctime"](_now() if at is None else at)
    datetime.datetime, datetime.date = Moment, Day
    _utime = os.utime
    os.utime = lambda path, times=None, **more: _utime(path, times and tuple(at - _shift() for at in times), **more)

if _far := int(os.environ.get("CHORASTRA_LOCAL_PORT_SHIFT") or 0):
    _connect = socket.socket.connect

    def _connect_far(self, place):
        if isinstance(place, tuple) and place[1] in (11434, 1234, 8081):
            place = (place[0], place[1] + _far, *place[2:])
        return _connect(self, place)
    socket.socket.connect = _connect_far

if _language := os.environ.get("CHORASTRA_SYSTEM_LANGUAGE"):
    import locale
    locale.getlocale = lambda *_: (_language.replace("-", "_"), "UTF-8")

if __name__ == "sitecustomize":
    # A test may have one of its own, which takes the place of a command. Hidden by this one, the real command would run.
    for _folder in sys.path:
        _other = os.path.join(_folder, "sitecustomize.py")
        if os.path.isfile(_other) and not os.path.samefile(_other, __file__):
            with open(_other, encoding="utf-8") as _file:
                exec(compile(_file.read(), _other, "exec"), {"__name__": __name__, "__file__": _other})
            break
