#!/usr/bin/env python3
"""razerctl - configure a Razer Pro Click V2 on Windows without Synapse.

No kernel driver and no third-party packages: Windows' built-in HID driver
already runs the mouse; this tool only sends Razer's 90-byte configuration
packets as HID feature reports (protocol as documented by the OpenRazer
project). Settings are written to the mouse's own memory, so they persist
across reboots and other computers and nothing has to stay running.

Run `python razerctl.py --help` for the commands.
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import sys
import time

RAZER_VID = 0x1532
# pid -> (name, transaction id)
DEVICES = {
    0x00D0: ("Razer Pro Click V2 (wired)", 0x1F),
    0x00D1: ("Razer Pro Click V2 (wireless dongle)", 0x1F),
}

REPORT_LEN = 90          # Razer packet, without the HID report id byte
VARSTORE = 0x01          # write to persistent storage
LED_ZERO = 0x00          # the Pro Click V2 underglow is addressed as LED 0

STATUS = {0x00: "new", 0x01: "busy", 0x02: "ok", 0x03: "failure",
          0x04: "the dongle answered but the mouse did not - wake it up and check its "
                "switch is on 2.4 GHz (not Bluetooth/off)",
          0x05: "not supported"}


class RazerError(Exception):
    pass


# --------------------------------------------------------------------------
# Win32 plumbing
# --------------------------------------------------------------------------
class GUID(ctypes.Structure):
    _fields_ = [("Data1", ctypes.c_ulong), ("Data2", ctypes.c_ushort),
                ("Data3", ctypes.c_ushort), ("Data4", ctypes.c_ubyte * 8)]


class SP_DEVICE_INTERFACE_DATA(ctypes.Structure):
    _fields_ = [("cbSize", wt.DWORD), ("InterfaceClassGuid", GUID),
                ("Flags", wt.DWORD), ("Reserved", ctypes.c_void_p)]


class HIDD_ATTRIBUTES(ctypes.Structure):
    _fields_ = [("Size", ctypes.c_ulong), ("VendorID", ctypes.c_ushort),
                ("ProductID", ctypes.c_ushort), ("VersionNumber", ctypes.c_ushort)]


class HIDP_CAPS(ctypes.Structure):
    _fields_ = [("Usage", ctypes.c_ushort), ("UsagePage", ctypes.c_ushort),
                ("InputReportByteLength", ctypes.c_ushort),
                ("OutputReportByteLength", ctypes.c_ushort),
                ("FeatureReportByteLength", ctypes.c_ushort),
                ("Reserved", ctypes.c_ushort * 17),
                ("Counts", ctypes.c_ushort * 10)]


setupapi = ctypes.WinDLL("setupapi", use_last_error=True)
hid = ctypes.WinDLL("hid", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)

INVALID_HANDLE = ctypes.c_void_p(-1).value
DIGCF_PRESENT, DIGCF_DEVICEINTERFACE = 0x02, 0x10
FILE_SHARE_RW = 0x01 | 0x02
OPEN_EXISTING = 3
HIDP_STATUS_SUCCESS = 0x00110000

setupapi.SetupDiGetClassDevsW.restype = ctypes.c_void_p
setupapi.SetupDiGetClassDevsW.argtypes = [ctypes.POINTER(GUID), wt.LPCWSTR, wt.HWND, wt.DWORD]
setupapi.SetupDiEnumDeviceInterfaces.restype = wt.BOOL
setupapi.SetupDiEnumDeviceInterfaces.argtypes = [
    ctypes.c_void_p, ctypes.c_void_p, ctypes.POINTER(GUID), wt.DWORD,
    ctypes.POINTER(SP_DEVICE_INTERFACE_DATA)]
setupapi.SetupDiGetDeviceInterfaceDetailW.restype = wt.BOOL
setupapi.SetupDiGetDeviceInterfaceDetailW.argtypes = [
    ctypes.c_void_p, ctypes.POINTER(SP_DEVICE_INTERFACE_DATA), ctypes.c_void_p,
    wt.DWORD, ctypes.POINTER(wt.DWORD), ctypes.c_void_p]
setupapi.SetupDiDestroyDeviceInfoList.argtypes = [ctypes.c_void_p]

kernel32.CreateFileW.restype = ctypes.c_void_p
kernel32.CreateFileW.argtypes = [wt.LPCWSTR, wt.DWORD, wt.DWORD, ctypes.c_void_p,
                                 wt.DWORD, wt.DWORD, ctypes.c_void_p]
kernel32.CloseHandle.argtypes = [ctypes.c_void_p]

hid.HidD_GetHidGuid.argtypes = [ctypes.POINTER(GUID)]
hid.HidD_GetAttributes.restype = ctypes.c_ubyte
hid.HidD_GetAttributes.argtypes = [ctypes.c_void_p, ctypes.POINTER(HIDD_ATTRIBUTES)]
hid.HidD_GetPreparsedData.restype = ctypes.c_ubyte
hid.HidD_GetPreparsedData.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p)]
hid.HidD_FreePreparsedData.argtypes = [ctypes.c_void_p]
hid.HidP_GetCaps.restype = ctypes.c_long
hid.HidP_GetCaps.argtypes = [ctypes.c_void_p, ctypes.POINTER(HIDP_CAPS)]
hid.HidD_SetFeature.restype = ctypes.c_ubyte
hid.HidD_SetFeature.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_ulong]
hid.HidD_GetFeature.restype = ctypes.c_ubyte
hid.HidD_GetFeature.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_ulong]


def _open(path):
    # Access 0 is enough for feature reports and works even on the mouse and
    # keyboard collections that Windows keeps opened exclusively.
    h = kernel32.CreateFileW(path, 0, FILE_SHARE_RW, None, OPEN_EXISTING, 0, None)
    return None if h in (None, INVALID_HANDLE) else h


def enumerate_hid(vid=RAZER_VID):
    """Yield dicts describing every present HID collection of the vendor."""
    guid = GUID()
    hid.HidD_GetHidGuid(ctypes.byref(guid))
    devs = setupapi.SetupDiGetClassDevsW(ctypes.byref(guid), None, None,
                                         DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)
    if devs in (None, INVALID_HANDLE):
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        index = 0
        while True:
            ifd = SP_DEVICE_INTERFACE_DATA()
            ifd.cbSize = ctypes.sizeof(ifd)
            if not setupapi.SetupDiEnumDeviceInterfaces(devs, None, ctypes.byref(guid),
                                                        index, ctypes.byref(ifd)):
                break
            index += 1
            need = wt.DWORD(0)
            setupapi.SetupDiGetDeviceInterfaceDetailW(devs, ctypes.byref(ifd), None, 0,
                                                      ctypes.byref(need), None)
            buf = ctypes.create_string_buffer(need.value)
            # SP_DEVICE_INTERFACE_DETAIL_DATA_W.cbSize: 8 on 64-bit, 6 on 32-bit
            ctypes.cast(buf, ctypes.POINTER(wt.DWORD))[0] = 8 if ctypes.sizeof(ctypes.c_void_p) == 8 else 6
            if not setupapi.SetupDiGetDeviceInterfaceDetailW(devs, ctypes.byref(ifd), buf,
                                                             need, None, None):
                continue
            path = ctypes.wstring_at(ctypes.addressof(buf) + 4)
            h = _open(path)
            if not h:
                continue
            try:
                attr = HIDD_ATTRIBUTES()
                attr.Size = ctypes.sizeof(attr)
                if not hid.HidD_GetAttributes(h, ctypes.byref(attr)) or attr.VendorID != vid:
                    continue
                info = {"path": path, "pid": attr.ProductID, "usage_page": 0, "usage": 0,
                        "feature_len": 0, "input_len": 0, "output_len": 0}
                pp = ctypes.c_void_p()
                if hid.HidD_GetPreparsedData(h, ctypes.byref(pp)):
                    caps = HIDP_CAPS()
                    if hid.HidP_GetCaps(pp, ctypes.byref(caps)) == HIDP_STATUS_SUCCESS:
                        info.update(usage_page=caps.UsagePage, usage=caps.Usage,
                                    feature_len=caps.FeatureReportByteLength,
                                    input_len=caps.InputReportByteLength,
                                    output_len=caps.OutputReportByteLength)
                    hid.HidD_FreePreparsedData(pp)
                yield info
            finally:
                kernel32.CloseHandle(h)
    finally:
        setupapi.SetupDiDestroyDeviceInfoList(devs)


# --------------------------------------------------------------------------
# Razer protocol
# --------------------------------------------------------------------------
class RazerMouse:
    def __init__(self, pid=None, wait=0.035, verbose=False):
        self.wait = wait
        self.verbose = verbose
        cands = [d for d in enumerate_hid()
                 if d["feature_len"] == REPORT_LEN + 1
                 and (d["pid"] == pid if pid else d["pid"] in DEVICES)]
        if not cands:
            raise RazerError("No supported Razer mouse found (is the dongle/cable plugged in?). "
                             "Try `probe` to see what is connected.")
        self.handle = None
        last = None
        for d in cands:
            h = _open(d["path"])
            if not h:
                continue
            self.handle, self.pid, self.path = h, d["pid"], d["path"]
            self.name, self.tid = DEVICES.get(d["pid"], ("Razer device %04X" % d["pid"], 0x1F))
            try:
                self.firmware()          # proves this collection carries the protocol
                return
            except RazerError as e:
                last = e
                kernel32.CloseHandle(h)
                self.handle = None
        raise RazerError("Found the device but it did not answer: %s" % last)

    def close(self):
        if self.handle:
            kernel32.CloseHandle(self.handle)
            self.handle = None

    def command(self, cls, cmd, size, args=b""):
        """Send one command; return the 80 argument bytes of the reply."""
        pkt = bytearray(REPORT_LEN)
        pkt[1] = self.tid
        pkt[5] = size
        pkt[6] = cls
        pkt[7] = cmd
        pkt[8:8 + len(args)] = bytes(args)
        crc = 0
        for b in pkt[2:88]:
            crc ^= b
        pkt[88] = crc
        out = (ctypes.c_ubyte * (REPORT_LEN + 1))(0, *pkt)
        if self.verbose:
            print("  -> " + bytes(pkt[:8 + max(size, 1)]).hex(" "), file=sys.stderr)
        if not hid.HidD_SetFeature(self.handle, out, len(out)):
            raise RazerError("HidD_SetFeature failed: %s" % ctypes.WinError(ctypes.get_last_error()))
        status = None
        for _ in range(12):
            time.sleep(self.wait)
            inp = (ctypes.c_ubyte * (REPORT_LEN + 1))()
            if not hid.HidD_GetFeature(self.handle, inp, len(inp)):
                raise RazerError("HidD_GetFeature failed: %s" % ctypes.WinError(ctypes.get_last_error()))
            r = bytes(inp)[1:]
            status = r[0]
            if self.verbose:
                print("  <- " + r[:8 + max(r[5], 1)].hex(" "), file=sys.stderr)
            if r[6] != cls or r[7] != cmd or status in (0x00, 0x01):
                continue                 # stale reply or still busy: read again
            if status == 0x02:
                return r[8:88]
            break
        raise RazerError("command %02X/%02X: %s" % (cls, cmd, STATUS.get(status, "no reply")))

    # ---- identity
    def firmware(self):
        r = self.command(0x00, 0x81, 0x02)
        return "%d.%02d" % (r[0], r[1])

    def serial(self):
        r = self.command(0x00, 0x82, 0x16)
        return r[:22].split(b"\0")[0].decode("ascii", "replace")

    # ---- sensor
    def get_dpi(self):
        r = self.command(0x04, 0x85, 0x07, [VARSTORE])
        return (r[1] << 8 | r[2], r[3] << 8 | r[4])

    def set_dpi(self, x, y=None):
        y = x if y is None else y
        self.command(0x04, 0x05, 0x07, [VARSTORE, x >> 8, x & 0xFF, y >> 8, y & 0xFF, 0, 0])

    def get_dpi_stages(self):
        """Return (active stage number 1..n, [(x, y), ...])."""
        r = self.command(0x04, 0x86, 0x26, [VARSTORE])
        active_id, count = r[1], r[2]
        stages, active = [], 1
        for i in range(count):
            o = 3 + i * 7
            if r[o] == active_id:
                active = i + 1
            stages.append((r[o + 1] << 8 | r[o + 2], r[o + 3] << 8 | r[o + 4]))
        return active, stages

    def set_dpi_stages(self, stages, active=1):
        if not 1 <= len(stages) <= 5:
            raise RazerError("1 to 5 DPI stages are allowed")
        if not 1 <= active <= len(stages):
            raise RazerError("active stage must be between 1 and %d" % len(stages))
        args = [VARSTORE, active, len(stages)]
        for i, (x, y) in enumerate(stages):
            args += [i, x >> 8, x & 0xFF, y >> 8, y & 0xFF, 0, 0]
        self.command(0x04, 0x06, 0x26, args)

    POLL = {0x01: 1000, 0x02: 500, 0x08: 125}

    def get_poll_rate(self):
        r = self.command(0x00, 0x85, 0x01)
        return self.POLL.get(r[0], 0)

    def set_poll_rate(self, hz):
        code = {v: k for k, v in self.POLL.items()}.get(hz)
        if code is None:
            raise RazerError("poll rate must be 125, 500 or 1000")
        self.command(0x00, 0x05, 0x01, [code])

    # ---- power
    def battery(self):
        return round(self.command(0x07, 0x80, 0x02)[1] * 100 / 255)

    def charging(self):
        return bool(self.command(0x07, 0x84, 0x02)[1])

    def get_idle_time(self):
        r = self.command(0x07, 0x83, 0x02)
        return r[0] << 8 | r[1]

    def set_idle_time(self, seconds):
        if not 60 <= seconds <= 900:
            raise RazerError("idle time must be 60..900 seconds")
        self.command(0x07, 0x03, 0x02, [seconds >> 8, seconds & 0xFF])

    def get_low_battery(self):
        return round(self.command(0x07, 0x81, 0x01)[0] * 100 / 255)

    def set_low_battery(self, percent):
        if not 5 <= percent <= 50:
            raise RazerError("low-battery threshold must be 5..50 percent")
        self.command(0x07, 0x01, 0x01, [round(percent * 255 / 100)])

    # ---- lighting (extended matrix effects)
    def get_brightness(self):
        return round(self.command(0x0F, 0x84, 0x03, [VARSTORE, LED_ZERO])[2] * 100 / 255)

    def set_brightness(self, percent):
        if not 0 <= percent <= 100:
            raise RazerError("brightness must be 0..100")
        self.command(0x0F, 0x04, 0x03, [VARSTORE, LED_ZERO, round(percent * 255 / 100)])

    def light_off(self):
        self.command(0x0F, 0x02, 0x06, [VARSTORE, LED_ZERO, 0x00])

    def light_static(self, rgb):
        self.command(0x0F, 0x02, 0x09, [VARSTORE, LED_ZERO, 0x01, 0, 0, 0x01, *rgb])

    def light_breath(self, rgb):
        self.command(0x0F, 0x02, 0x09, [VARSTORE, LED_ZERO, 0x02, 0x01, 0, 0x01, *rgb])

    def light_spectrum(self):
        self.command(0x0F, 0x02, 0x06, [VARSTORE, LED_ZERO, 0x03])

    def light_wave(self, direction=1):
        self.command(0x0F, 0x02, 0x06, [VARSTORE, LED_ZERO, 0x04, direction, 0x28])


# --------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------
def parse_rgb(text):
    t = text.lstrip("#")
    if len(t) != 6:
        raise argparse.ArgumentTypeError("colour must look like ff8800")
    try:
        return tuple(bytes.fromhex(t))
    except ValueError:
        raise argparse.ArgumentTypeError("colour must look like ff8800")


def parse_stage(text):
    try:
        parts = [int(p) for p in text.lower().split("x")]
    except ValueError:
        raise argparse.ArgumentTypeError("a stage is a DPI number, or XxY (e.g. 1600 or 1600x800)")
    if len(parts) == 1:
        parts *= 2
    if len(parts) != 2:
        raise argparse.ArgumentTypeError("a stage is a DPI number, or XxY")
    return tuple(parts)


def check_dpi(*values):
    for v in values:
        if not 100 <= v <= 30000:
            raise RazerError("DPI must be between 100 and 30000")


def fmt_dpi(xy):
    return str(xy[0]) if xy[0] == xy[1] else "%dx%d" % xy


def cmd_probe(_args):
    found = False
    for d in enumerate_hid():
        found = True
        mark = "  <- config channel candidate" if d["feature_len"] == REPORT_LEN + 1 else ""
        print("pid %04X  usage %04X:%04X  in %3d  out %3d  feature %3d%s" % (
            d["pid"], d["usage_page"], d["usage"], d["input_len"], d["output_len"],
            d["feature_len"], mark))
        print("   " + d["path"])
    if not found:
        print("No Razer HID devices present.")


def show_info(m):
    print(m.name)
    print("  firmware      %s" % m.firmware())
    for label, fn in (
        ("serial", m.serial),
        ("battery", lambda: "%d%%%s" % (m.battery(), " (charging)" if m.charging() else "")),
        ("dpi", lambda: fmt_dpi(m.get_dpi())),
        ("dpi stages", lambda: stages_text(m)),
        ("poll rate", lambda: "%d Hz" % m.get_poll_rate()),
        ("idle sleep", lambda: "%d s" % m.get_idle_time()),
        ("low battery", lambda: "%d%%" % m.get_low_battery()),
        ("brightness", lambda: "%d%%" % m.get_brightness()),
    ):
        try:
            print("  %-13s %s" % (label, fn()))
        except RazerError as e:
            print("  %-13s (unavailable: %s)" % (label, e))


def stages_text(m):
    active, stages = m.get_dpi_stages()
    return "  ".join(("[%s]" if i + 1 == active else "%s") % fmt_dpi(s)
                     for i, s in enumerate(stages))


def main(argv=None):
    p = argparse.ArgumentParser(prog="razerctl", description=__doc__.split("\n\n")[0])
    p.add_argument("-v", "--verbose", action="store_true", help="print raw packets")
    p.add_argument("--pid", type=lambda s: int(s, 16), help="USB product id in hex (default: auto)")
    sub = p.add_subparsers(dest="cmd")

    sub.add_parser("info", help="show everything (default)")
    sub.add_parser("probe", help="list the Razer HID interfaces Windows exposes")
    sub.add_parser("battery", help="battery level and charging state")

    s = sub.add_parser("dpi", help="get or set the current DPI")
    s.add_argument("x", nargs="?", type=int)
    s.add_argument("y", nargs="?", type=int, help="separate vertical DPI (optional)")

    s = sub.add_parser("stages", help="get or set the DPI-button stages, e.g. `stages 800 1600 3200 -a 2`")
    s.add_argument("stage", nargs="*", type=parse_stage)
    s.add_argument("-a", "--active", type=int, help="stage to switch to (1-based)")

    s = sub.add_parser("poll", help="get or set the polling rate (125/500/1000 Hz)")
    s.add_argument("hz", nargs="?", type=int)

    s = sub.add_parser("idle", help="get or set seconds of inactivity before sleep (60..900)")
    s.add_argument("seconds", nargs="?", type=int)

    s = sub.add_parser("lowbat", help="get or set the low-battery warning threshold in percent")
    s.add_argument("percent", nargs="?", type=int)

    s = sub.add_parser("brightness", help="get or set lighting brightness (0..100)")
    s.add_argument("percent", nargs="?", type=int)

    s = sub.add_parser("light", help="lighting effect")
    s.add_argument("effect", choices=["off", "static", "breath", "spectrum", "wave"])
    s.add_argument("value", nargs="?", help="colour rrggbb for static/breath; left/right for wave")

    s = sub.add_parser("raw", help="send a raw command: CLASS ID SIZE [ARG ...] (all hex)")
    s.add_argument("bytes", nargs="+", type=lambda t: int(t, 16))

    a = p.parse_args(argv)
    if a.cmd == "probe":
        cmd_probe(a)
        return 0

    try:
        m = RazerMouse(pid=a.pid, verbose=a.verbose)
    except RazerError as e:
        print("error: %s" % e, file=sys.stderr)
        return 1
    try:
        if a.cmd in (None, "info"):
            show_info(m)
        elif a.cmd == "battery":
            print("%d%%%s" % (m.battery(), " (charging)" if m.charging() else ""))
        elif a.cmd == "dpi":
            if a.x is not None:
                check_dpi(a.x, a.y if a.y is not None else a.x)
                m.set_dpi(a.x, a.y)
            print(fmt_dpi(m.get_dpi()))
        elif a.cmd == "stages":
            if a.stage:
                for st in a.stage:
                    check_dpi(*st)
                m.set_dpi_stages(a.stage, a.active or 1)
            elif a.active:
                m.set_dpi_stages(m.get_dpi_stages()[1], a.active)
            print(stages_text(m))
        elif a.cmd == "poll":
            if a.hz is not None:
                m.set_poll_rate(a.hz)
            print("%d Hz" % m.get_poll_rate())
        elif a.cmd == "idle":
            if a.seconds is not None:
                m.set_idle_time(a.seconds)
            print("%d s" % m.get_idle_time())
        elif a.cmd == "lowbat":
            if a.percent is not None:
                m.set_low_battery(a.percent)
            print("%d%%" % m.get_low_battery())
        elif a.cmd == "brightness":
            if a.percent is not None:
                m.set_brightness(a.percent)
            print("%d%%" % m.get_brightness())
        elif a.cmd == "light":
            if a.effect == "off":
                m.light_off()
            elif a.effect in ("static", "breath"):
                if not a.value:
                    raise RazerError("%s needs a colour, e.g. `light %s 00ff88`" % (a.effect, a.effect))
                rgb = parse_rgb(a.value)
                (m.light_static if a.effect == "static" else m.light_breath)(rgb)
            elif a.effect == "spectrum":
                m.light_spectrum()
            elif a.effect == "wave":
                m.light_wave(2 if a.value == "right" else 1)
            print("ok")
        elif a.cmd == "raw":
            if len(a.bytes) < 3:
                raise RazerError("raw needs at least CLASS ID SIZE")
            cls, cid, size, *args = a.bytes
            print(m.command(cls, cid, size, args)[:max(size, 1)].hex(" "))
        return 0
    except (RazerError, argparse.ArgumentTypeError) as e:
        print("error: %s" % e, file=sys.stderr)
        return 1
    finally:
        m.close()


if __name__ == "__main__":
    sys.exit(main())
