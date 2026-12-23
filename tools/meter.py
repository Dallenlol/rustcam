"""[INPUT]: depends on Win32 QueryProcessCycleTime, K32GetProcessMemoryInfo and Toolhelp32 through ctypes
[OUTPUT]: provides measure(pids, seconds) and a command line: meter.py [--seconds N] <exe name or pid>...
[POS]: the score source of the efficiency loop; one meter for RustCam and for the apps it is compared with
[PROTOCOL]: Update this header on change, then check AGENTS.md"""
import argparse, ctypes, json, subprocess, sys, time
from ctypes import wintypes as w

k = ctypes.WinDLL("kernel32", use_last_error=True)
k.OpenProcess.restype = w.HANDLE
k.OpenProcess.argtypes = [w.DWORD, w.BOOL, w.DWORD]
k.QueryProcessCycleTime.argtypes = [w.HANDLE, ctypes.POINTER(ctypes.c_ulonglong)]
QUERY = 0x1000 | 0x0010


class Mem(ctypes.Structure):
    _fields_ = [("cb", w.DWORD), ("faults", w.DWORD)] + [(n, ctypes.c_size_t) for n in (
        "peak_ws", "ws", "a", "b", "c", "d", "pagefile", "peak_pagefile", "private")]


k.K32GetProcessMemoryInfo.argtypes = [w.HANDLE, ctypes.POINTER(Mem), w.DWORD]


def cycles(h):
    c = ctypes.c_ulonglong()
    if not k.QueryProcessCycleTime(h, ctypes.byref(c)):
        raise ctypes.WinError(ctypes.get_last_error())
    return c.value


def core_cycles_per_second():
    """Cycles one fully busy core is charged per second, measured on this process."""
    me, t0 = k.OpenProcess(QUERY, False, k.GetCurrentProcessId()), time.perf_counter()
    c0 = cycles(me)
    while time.perf_counter() - t0 < 0.5:
        pass
    return (cycles(me) - c0) / (time.perf_counter() - t0)


def measure(pids, seconds):
    """CPU in percent of ONE core and private memory in MB, summed over the processes."""
    core = core_cycles_per_second()
    handles = [k.OpenProcess(QUERY, False, p) for p in pids]
    if not all(handles):
        raise ctypes.WinError(ctypes.get_last_error())
    t0, c0 = time.perf_counter(), [cycles(h) for h in handles]
    time.sleep(seconds)
    used, wall, mb = sum(cycles(h) - c for h, c in zip(handles, c0)), time.perf_counter() - t0, 0
    for h in handles:
        m = Mem(cb=ctypes.sizeof(Mem))
        k.K32GetProcessMemoryInfo(h, ctypes.byref(m), m.cb)
        mb += m.private / 2**20
    return {"processes": len(pids), "cpu_pct_of_core": round(used / wall / core * 100, 3), "private_mb": round(mb, 1), "seconds": round(wall, 1)}


def pids_of(name):
    if name.isdigit():
        return [int(name)]
    out = subprocess.run(["tasklist", "/fo", "csv", "/nh", "/fi", f"imagename eq {name}"], capture_output=True, text=True).stdout
    return [int(l.split('","')[1]) for l in out.splitlines() if l.startswith('"')]


if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("--seconds", type=float, default=10)
    a.add_argument("target", nargs="+")
    a = a.parse_args()
    for t in a.target:
        p = pids_of(t)
        print(json.dumps({"target": t, **(measure(p, a.seconds) if p else {"error": "not running"})}))
