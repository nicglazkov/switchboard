"""Announcing the server on the local network as _switchboard._tcp, so the iPhone app finds it without an address
typed in. The TXT record carries url=<the address to use>. Best effort, with what the machine has: a Mac's own dns-sd,
else python-zeroconf when installed (the server kit carries a copy in server/vendor, used only when the machine has
none), else avahi-publish on Linux, else nothing (logged)."""
import ipaddress, os, shutil, socket, subprocess, sys, threading
from urllib.parse import urlsplit

TYPE = '_switchboard._tcp'
_running = []  # what announces right now: ('zeroconf', its Zeroconf) or ('child', the tool's process), for stop()


def _lan(origin):
    """True for an address on the local network itself: a private IPv4 that is not Tailscale's 100.64.0.0/10."""
    try:
        ip = ipaddress.ip_address(urlsplit(origin).hostname or '')
    except ValueError:
        return False
    return ip.version == 4 and ip.is_private and ip not in ipaddress.ip_network('100.64.0.0/10')


def _here_only(origin):
    """True for an address that means the computer that uses it (127.0.0.1, localhost, 0.0.0.0), or no computer."""
    try:
        host = (urlsplit(origin).hostname or '').rstrip('.')
    except ValueError:
        return True
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        return host in ('', 'localhost')
    ip = getattr(ip, 'ipv4_mapped', None) or ip
    return ip.is_loopback or ip.is_unspecified


def _origins(cfg):
    """The configured origins another device can use."""
    return [o.rstrip('/') for o in (getattr(cfg, 'origins', None) or [])
            if isinstance(o, str) and o.startswith(('http://', 'https://')) and not _here_only(o)]


def reachable(cfg):
    """Whether another device can reach this server by address: it listens on more than this computer's own 127.0.0.1,
    or server.json names an address that something else passes on to it (a proxy, `tailscale serve`)."""
    for b in cfg.bind:
        try:
            if not ipaddress.ip_address(b).is_loopback:
                return True
        except ValueError:
            continue
    return bool(_origins(cfg))


def _url(port, cfg):
    """The address the phone should use: the first configured origin on the local network (this is only heard
    there), else the first configured origin, else this machine's .local name."""
    origins = _origins(cfg)
    if origins:
        return next((o for o in origins if _lan(o)), origins[0])
    return f'http://{socket.gethostname().split(".")[0].lower()}.local:{port}'


def _name():
    return f'Switchboard on {socket.gethostname().split(".")[0]}'[:63]


VENDOR = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'vendor')


def _zeroconf(vendor=VENDOR):
    """python-zeroconf's ServiceInfo and Zeroconf: the machine's own, else the kit's copy, else (None, None)."""
    for extra in (None, vendor):
        if extra:
            if not os.path.isdir(extra):
                break
            if extra not in sys.path:
                sys.path.append(extra)  # appended, so an installed zeroconf always wins
        try:
            from zeroconf import ServiceInfo, Zeroconf
            return ServiceInfo, Zeroconf
        except ImportError:
            continue
    return None, None


def _lan_ip():
    """This machine's address on the local network (the one its default route uses), or None."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(('192.0.2.1', 9))  # no packet is sent; it only picks the outgoing interface
        ip = s.getsockname()[0]
        return None if ip.startswith('127.') else ip
    except OSError:
        return None
    finally:
        s.close()


def _end_with_us(child):
    """Windows ends a program without telling it, so stop() never runs there. The child goes into a job that ends what is
    in it when its last handle closes, and ours closes when this program ends, however it does."""
    import ctypes, struct
    from ctypes import wintypes
    k = ctypes.WinDLL('kernel32', use_last_error=True)
    k.CreateJobObjectW.restype = wintypes.HANDLE
    k.CreateJobObjectW.argtypes = [ctypes.c_void_p, wintypes.LPCWSTR]
    k.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
    k.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
    limits = ctypes.create_string_buffer(144 if ctypes.sizeof(ctypes.c_void_p) == 8 else 112)
    struct.pack_into('<I', limits, 16, 0x2000)  # JOBOBJECT_EXTENDED_LIMIT_INFORMATION, KILL_ON_JOB_CLOSE
    job = k.CreateJobObjectW(None, None)
    if not (job and k.SetInformationJobObject(job, 9, limits, len(limits)) and k.AssignProcessToJobObject(job, int(child._handle))):
        raise ctypes.WinError(ctypes.get_last_error())


def announce(port, cfg, log, which=shutil.which, popen=subprocess.Popen, zeroconf=_zeroconf):
    """Starts announcing and returns how ('zeroconf', 'dns-sd', 'avahi'), or None when nothing on this machine can."""
    url = _url(port, cfg)
    # On a Mac the system announces for dns-sd. zeroconf would do it from this program, and macOS then asks whether
    # "python3.13" may find devices on local networks.
    ServiceInfo, Zeroconf = (None, None) if sys.platform == 'darwin' and which('dns-sd') else zeroconf()
    if Zeroconf:
        zc = None
        try:
            zc = Zeroconf()
            ip = _lan_ip()
            info = ServiceInfo(f'{TYPE}.local.', f'{_name()}.{TYPE}.local.', port=port, properties={'url': url},
                               server=f'{socket.gethostname().split(".")[0]}.local.',
                               addresses=[socket.inet_aton(ip)] if ip else None)
            threading.Thread(target=zc.register_service, args=(info,), daemon=True).start()
            _running.append(('zeroconf', zc))
            log(f'bonjour: announcing {url} (zeroconf)')
            return 'zeroconf'
        except Exception as e:
            if zc is not None:
                try:
                    zc.close()
                except Exception:
                    pass
            log(f'bonjour: zeroconf failed ({e})')
    for tool, args in (('dns-sd', ['-R', _name(), TYPE, 'local', str(port), f'url={url}']),
                       ('avahi-publish-service', [_name(), TYPE, str(port), f'url={url}'])):
        exe = which(tool)
        if not exe:
            continue
        try:
            # it announces for as long as it runs, and nothing ends it when the server ends: stop() does
            child = popen([exe] + args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
            _running.append(('child', child))
            if os.name == 'nt':
                try:
                    _end_with_us(child)
                except Exception as e:
                    log(f'bonjour: {tool} may stay when the server is ended ({e})')
            log(f'bonjour: announcing {url} ({tool})')
            return 'dns-sd' if tool == 'dns-sd' else 'avahi'
        except OSError as e:
            log(f'bonjour: {tool} failed ({e})')
    log('bonjour: not announced (install python3-zeroconf, or avahi-utils on Linux, for the iPhone app to find this server)')
    return None


def stop(log=None, wait=2):
    """Stops announcing: ends the tool that was started (dns-sd, avahi-publish-service), or takes the zeroconf
    record back. The server calls this when it stops and before it restarts into keys only. Safe to call twice,
    and with nothing announced. How many announcements it ended."""
    n = 0
    while _running:
        kind, it = _running.pop()
        try:
            if kind == 'child':
                if it.poll() is None:
                    it.terminate()
                    try:
                        it.wait(timeout=wait)
                    except subprocess.TimeoutExpired:
                        it.kill()
                        it.wait(timeout=wait)
            else:
                t = threading.Thread(target=it.close, daemon=True)  # says goodbye on the network: bounded
                t.start()
                t.join(wait)
            n += 1
        except Exception as e:
            if log:
                log(f'bonjour: could not stop announcing ({e})')
    if n and log:
        log('bonjour: no longer announcing')
    return n
