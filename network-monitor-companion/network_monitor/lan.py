"""Appareils présents sur le réseau local (table de voisinage du noyau)."""

import ipaddress
import re
import socket
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

IP_NEIGH = "ip"

# Un seul pool pour toutes les résolutions : le quitter ne doit pas attendre
# un nom bloqué. Les requêtes restent bornées par le délai global.
_DNS_POOL = ThreadPoolExecutor(max_workers=8, thread_name_prefix="lan-dns")


def _run(args, timeout=6):
    result = subprocess.run(args, capture_output=True, text=True, timeout=timeout, check=False)
    return result.stdout if result.returncode == 0 else ""


def local_addresses():
    """Adresses IP de cette machine."""
    addresses = set()
    for line in _run([IP_NEIGH, "-o", "addr", "show"]).splitlines():
        match = re.search(r"inet6? (\S+)/", line)
        if match:
            addresses.add(match.group(1).split("%")[0])
    return addresses


def wireless_interfaces():
    """Interfaces Wi-Fi de la machine, lues dans /sys (aucun privilège)."""
    base = Path("/sys/class/net")
    try:
        names = [entry.name for entry in base.iterdir() if (entry / "wireless").exists()]
    except OSError:
        return []
    return sorted(names)


# Familles d'interfaces qui recopient des octets déjà comptés sur le lien
# physique : ponts de conteneurs (docker0, br-*, cni0), ponts libvirt/vmnet,
# tunnels (wg*, tun*, tap*, tailscale0, zt*) et interfaces de shaping (ifb*).
VIRTUAL_PREFIXES = (
    "veth",
    "docker",
    "br-",
    "virbr",
    "vmnet",
    "lxc",
    "cni",
    "flannel",
    "wg",
    "tun",
    "tap",
    "zt",
    "tailscale",
    "ifb",
)


def virtual_interfaces(base=Path("/sys/class/net")):
    """Interfaces virtuelles (ponts, conteneurs, tunnels), lues dans /sys.

    Ces interfaces ne portent pas de trafic propre : les mêmes octets sont
    déjà comptés sur le lien physique. L'absence du lien `device` n'est pas un
    critère : les agrégats (`bond0`), les VLAN (`eth0.100`) et les liens PPP
    (`ppp0`, données mobiles) n'en ont pas non plus et comptent réellement.
    """
    try:
        entries = sorted(base.iterdir())
    except OSError:
        return []
    names = []
    for entry in entries:
        name = entry.name
        if name.startswith(VIRTUAL_PREFIXES) or (entry / "bridge").exists() or (
            entry / "tun_flags"
        ).exists():
            names.append(name)
    return names


def canonical_address(text):
    """Forme canonique d'une adresse IP, sans zone ; IPv4-mapped ramenée en IPv4.

    `ss` expose parfois une socket IPv4 comme `::ffff:192.168.0.26` alors que
    `ip addr` ne liste que `192.168.0.26`. Les deux formes désignent la même
    adresse et doivent donc partager la même clé de table et d'interface.
    """
    value = (text or "").strip().split("%", 1)[0]
    try:
        parsed = ipaddress.ip_address(value)
    except ValueError:
        return ""
    if getattr(parsed, "ipv4_mapped", None) is not None:
        parsed = parsed.ipv4_mapped
    return parsed.compressed


def parse_interface_addresses(output):
    """Mappe les adresses IP locales vers leur interface.

    Une adresse présente sur plusieurs interfaces est marquée ambiguë (`None`)
    pour éviter d'attribuer une socket au mauvais réseau.
    """
    addresses = {}
    for line in (output or "").splitlines():
        fields = line.split()
        if len(fields) < 4 or fields[2] not in ("inet", "inet6"):
            continue
        interface = fields[1].split("@", 1)[0]
        try:
            raw = str(ipaddress.ip_interface(fields[3]).ip)
        except ValueError:
            continue
        address = canonical_address(raw)
        if not address:
            continue
        previous = addresses.get(address)
        if previous is None and address in addresses:
            continue
        addresses[address] = interface if previous is None else (interface if previous == interface else None)
    return addresses


def interface_for_address(address, addresses):
    """Résout l'interface d'une adresse locale ; renvoie vide si ambiguë/inconnue."""
    text = (address or "").strip()
    if "%" in text:
        host, scope = text.split("%", 1)
        if scope:
            return scope.split("/", 1)[0]
        text = host
    host = canonical_address(text)
    if not host:
        return ""
    interface = addresses.get(host)
    return interface if isinstance(interface, str) else ""


def interface_addresses():
    """Adresses configurées, interrogées sans privilèges."""
    try:
        output = _run([IP_NEIGH, "-o", "addr", "show"])
    except (OSError, subprocess.SubprocessError):
        return {}
    return parse_interface_addresses(output)


def _nmcli_connected_wifi():
    """(ssid, interface) d'après NetworkManager, ou ("", "")."""
    iface = ""
    for line in _run(["nmcli", "-t", "-f", "DEVICE,TYPE,STATE", "device", "status"]).splitlines():
        fields = line.split(":")
        if len(fields) >= 3 and fields[1] == "wifi" and fields[2] == "connected":
            iface = fields[0]
            break
    for line in _run(
        ["nmcli", "--rescan", "no", "-t", "-f", "active,ssid", "dev", "wifi"]
    ).splitlines():
        if line.startswith("oui:"):
            ssid = line.split(":", 1)[1].strip()
            return ssid, iface or (wireless_interfaces() or [""])[0]
    return "", ""


def _iw_connected_wifi(interfaces):
    """(ssid, interface) d'après `iw`, quand nmcli n'est pas disponible."""
    for name in interfaces:
        for line in _run(["iw", "dev", name, "link"]).splitlines():
            text = line.strip()
            if text.startswith("SSID:"):
                ssid = text.split(":", 1)[1].strip()
                if ssid:
                    return ssid, name
    return "", ""


def current_ssid(interface=None):
    """SSID connecté et interface Wi-Fi, sans privilèges.

    `iw dev <iface> link` lit l'association courante sans déclencher de scan et
    sans dbus ; il est essayé d'abord. NetworkManager (`nmcli`, sans rescan)
    sert de repli. Aucun outil disponible ou aucun Wi-Fi connecté renvoie
    ("", "").
    """
    interfaces = [interface] if interface else wireless_interfaces()
    try:
        ssid, iface = _iw_connected_wifi(interfaces)
    except (OSError, subprocess.SubprocessError):
        ssid, iface = "", ""
    if ssid:
        return ssid, iface
    try:
        ssid, iface = _nmcli_connected_wifi()
    except (OSError, subprocess.SubprocessError):
        return "", ""
    if ssid and (not interface or iface == interface):
        return ssid, iface
    return "", ""


def gateway():
    """(ip, interface) de la passerelle par défaut, ou (None, None)."""
    for line in _run([IP_NEIGH, "route", "show", "default"]).splitlines():
        fields = line.split()
        if "via" in fields:
            ip = fields[fields.index("via") + 1]
            dev = fields[fields.index("dev") + 1] if "dev" in fields else None
            return ip, dev
    return None, None


def _hostnames(ips, timeout=1.5):
    """Noms DNS de plusieurs IP, en parallèle, avec un délai global réel.

    L'ancien code créait un pool par IP : sortir du `with` attendait la fin du
    fil, donc le délai de 1,5 s n'était jamais respecté. Ici le pool est
    partagé et n'est pas fermé à chaque appel.
    """
    deadline = time.monotonic() + timeout
    futures = {ip: _DNS_POOL.submit(socket.gethostbyaddr, ip) for ip in ips}
    names = {}
    for ip, future in futures.items():
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            names[ip] = ""
            continue
        try:
            names[ip] = future.result(timeout=remaining)[0]
        except Exception:
            names[ip] = ""
    return names


def _hostname(ip):
    try:
        return _DNS_POOL.submit(socket.gethostbyaddr, ip).result(timeout=1.5)[0]
    except Exception:
        return ""


def subnets(limit=1024):
    """Réseaux IPv4 locaux à sonder (bornés pour rester rapides)."""
    networks = []
    for line in _run([IP_NEIGH, "-o", "-4", "addr", "show"]).splitlines():
        match = re.search(r"inet (\d+\.\d+\.\d+\.\d+/\d+)", line)
        if not match:
            continue
        try:
            network = ipaddress.ip_interface(match.group(1)).network
        except ValueError:
            continue
        if network.num_addresses <= limit and network not in networks:
            networks.append(network)
    return networks


def scan(ip_texts=None):
    """Balayage de découverte nmap (sans privilèges) ; renvoie les IP trouvées."""
    networks = subnets()
    if not networks:
        return set()
    found = set()
    for network in networks:
        try:
            output = _run(["nmap", "-sn", "-T4", str(network)], timeout=120)
        except (OSError, subprocess.SubprocessError):
            continue
        for line in output.splitlines():
            match = re.search(r"Nmap scan report for (?:\S+ \()?([0-9.]+)", line)
            if match:
                found.add(match.group(1))
    return found


def discover():
    """Balayage actif puis lecture de la table ARP (les MAC se remplissent)."""
    scan()
    return neighbors()


def neighbors(extra_ips=None, wifi=None):
    """Liste des voisins connus : nom, ip, mac, interface, état, rôle.

    `wifi` = (ssid, interface) déjà lu par l'appelant, pour éviter un second
    appel à nmcli/iw.
    """
    own = local_addresses()
    gw, gw_dev = gateway()
    devices = []
    seen = set()

    for line in _run([IP_NEIGH, "neigh", "show"]).splitlines():
        fields = line.split()
        if not fields:
            continue
        ip = fields[0]
        lladdr = fields[fields.index("lladdr") + 1] if "lladdr" in fields else ""
        dev = fields[fields.index("dev") + 1] if "dev" in fields else ""
        state = fields[-1] if fields[-1].isupper() else "UNKNOWN"
        if ip in seen:
            continue
        seen.add(ip)
        if state in ("FAILED", "INCOMPLETE"):
            continue
        role = ""
        if ip == gw:
            role = "Passerelle"
        elif ip in own:
            role = "Cet ordinateur"
        devices.append(
            {
                "name": "",
                "ip": ip.split("%")[0],
                "mac": lladdr,
                "interface": dev or gw_dev or "",
                "state": state,
                "role": role,
            }
        )

    for ip in extra_ips or ():
        if ip in seen or ip in own:
            continue
        seen.add(ip)
        devices.append(
            {
                "name": "",
                "ip": ip,
                "mac": "",
                "interface": gw_dev or "",
                "state": "UP",
                "role": "Passerelle" if ip == gw else "",
            }
        )

    # SSID observé maintenant : il n'est jamais réattribué à l'historique.
    ssid, ssid_interface = current_ssid() if wifi is None else wifi
    for device in devices:
        device["ssid"] = ssid if ssid and device["interface"] == ssid_interface else ""

    # Résolution des noms en parallèle, avec délai global court.
    names = _hostnames([device["ip"] for device in devices])
    for device in devices:
        device["name"] = names.get(device["ip"], "")
    for device in devices:
        if not device["name"]:
            device["name"] = device["role"] or device["ip"]

    def sort_key(device):
        try:
            address = ipaddress.ip_address(device["ip"].split("%")[0])
        except ValueError:
            return (2, 0)
        # IPv4 puis IPv6 : comparer les deux familles lève TypeError.
        return (0 if address.version == 4 else 1, int(address))

    devices.sort(key=sort_key)
    return devices


def discover_merged(wifi=None):
    """Balayage actif + table ARP, en gardant aussi les hôtes vus par nmap."""
    found = scan()
    return neighbors(extra_ips=sorted(found), wifi=wifi)
