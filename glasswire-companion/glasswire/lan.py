"""Appareils présents sur le réseau local (table de voisinage du noyau)."""

import ipaddress
import re
import socket
import subprocess
from concurrent.futures import ThreadPoolExecutor

IP_NEIGH = "ip"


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


def gateway():
    """(ip, interface) de la passerelle par défaut, ou (None, None)."""
    for line in _run([IP_NEIGH, "route", "show", "default"]).splitlines():
        fields = line.split()
        if "via" in fields:
            ip = fields[fields.index("via") + 1]
            dev = fields[fields.index("dev") + 1] if "dev" in fields else None
            return ip, dev
    return None, None


def _hostname(ip):
    try:
        with ThreadPoolExecutor(max_workers=1) as pool:
            return pool.submit(socket.gethostbyaddr, ip).result(timeout=1.5)[0]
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


def neighbors(extra_ips=None):
    """Liste des voisins connus : nom, ip, mac, interface, état, rôle."""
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

    # Résolution des noms en parallèle, avec délai court.
    for device in devices:
        device["name"] = _hostname(device["ip"])
    for device in devices:
        if not device["name"]:
            device["name"] = device["role"] or device["ip"]

    def sort_key(device):
        try:
            return (0, ipaddress.ip_address(device["ip"]))
        except ValueError:
            return (1, ipaddress.ip_address("255.255.255.255"))

    devices.sort(key=sort_key)
    return devices


def discover_merged():
    """Balayage actif + table ARP, en gardant aussi les hôtes vus par nmap."""
    found = scan()
    return neighbors(extra_ips=sorted(found))
