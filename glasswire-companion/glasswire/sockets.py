"""Octets par socket TCP, sans KDE.

Même mesure que l'interface Rust : les compteurs cumulés du noyau
(`bytes_received` et `bytes_sent` de `tcp_info`) pour chaque socket, puis le
processus propriétaire par `/proc/<pid>/fd`. Ici la lecture passe par `ss`
(paquet iproute2, déjà présent pour `ip`), toujours sans privilèges.

L'adresse distante de chaque socket est conservée : elle permet d'agréger les
octets par IP dans `ip-hours.json`. Ce sont des octets TCP observés, pas tout le
trafic : l'UDP/QUIC, les connexions plus courtes qu'un relevé et les processus
invisibles manquent.

Limites : TCP seulement — l'UDP n'a pas de compteur par socket, donc le QUIC
n'est pas attribué — et une connexion plus courte qu'un relevé disparaît.
"""

import os
import re
import subprocess

INFO = re.compile(r"bytes_sent:(\d+).*bytes_received:(\d+)")
INODE = re.compile(r"ino:(\d+)")


def peer_address(text):
    """Adresse seule d'un champ `ss` (« 1.2.3.4:443 », « [::1]:80 », « *:* »)."""
    text = (text or "").strip()
    if not text:
        return ""
    if text.startswith("["):
        host = text[1:].split("]", 1)[0]
    elif text.count(":") > 1:
        # IPv6 sans crochets, avec ou sans port : on garde l'adresse entière.
        host = text.rsplit(":", 1)[0]
    else:
        host = text.rsplit(":", 1)[0]
    host = host.split("%", 1)[0]
    if host in ("", "*", "0.0.0.0", "::", "[::]"):
        return ""
    return host


def _loopback(address):
    """Vrai pour 127.0.0.0/8 et ::1 (adresse seule, sans le port)."""
    host = peer_address(address)
    return host.startswith("127.") or host == "::1"


def read():
    """[(inode, octets_reçus, octets_envoyés, adresse_distante)] des sockets TCP."""
    try:
        result = subprocess.run(
            ["ss", "-tinpH", "-e"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return []
    if result.returncode != 0:
        return []

    found = []
    current = None
    for line in result.stdout.splitlines():
        if line.startswith(("\t", " ")):
            if current is None:
                continue
            match = INFO.search(line)
            if match:
                inode, peer = current
                found.append((inode, int(match.group(2)), int(match.group(1)), peer))
                current = None
            continue
        current = None
        fields = line.split()
        if len(fields) < 5:
            continue
        inode = INODE.search(line)
        if not inode:
            continue
        peer = peer_address(fields[4])
        if not peer or _loopback(fields[3]) or _loopback(fields[4]):
            continue
        current = (int(inode.group(1)), peer)
    return found


def by_ip(rows, previous=None):
    """Agrège des relevés par adresse distante.

    `rows` : [(inode, rx, tx, ip)]. Si `previous` est donné (même forme), seuls
    les écarts positifs sont comptés ; sinon les valeurs sont prises telles
    quelles. Une socket sans adresse distante est ignorée.
    """
    before = {}
    if previous:
        for inode, rx, tx, _ip in previous:
            before[inode] = (rx, tx)
    totals = {}
    for inode, rx, tx, ip in rows:
        if not ip:
            continue
        if previous:
            old_rx, old_tx = before.get(inode, (rx, tx))
            rx = max(rx - old_rx, 0)
            tx = max(tx - old_tx, 0)
        if rx + tx == 0:
            continue
        slot = totals.setdefault(ip, [0, 0])
        slot[0] += rx
        slot[1] += tx
    return {ip: (value[0], value[1]) for ip, value in totals.items()}


def process_name(pid):
    """Nom de l'exécutable d'un PID, sans le suffixe « (deleted) »."""
    try:
        return os.path.basename(os.readlink(f"/proc/{pid}/exe")).replace(" (deleted)", "")
    except OSError:
        try:
            return open(f"/proc/{pid}/comm", encoding="utf-8").read().strip()
        except OSError:
            return "?"


def start_ticks(pid):
    """Date de démarrage d'un PID en horloge noyau, ou None."""
    try:
        text = open(f"/proc/{pid}/stat", encoding="utf-8").read()
    except OSError:
        return None
    try:
        rest = text.rsplit(")", 1)[1].split()
        # Après « (comm) » : état = champ 3, donc le champ 22 est le 20e jeton.
        return int(rest[19])
    except (IndexError, ValueError):
        return None


def owners():
    """{inode de socket: (pid, nom)} pour les processus visibles (même UID)."""
    mapping = {}
    try:
        procs = os.scandir("/proc")
    except OSError:
        return mapping
    with procs:
        for entry in procs:
            if not entry.name.isdigit():
                continue
            pid = int(entry.name)
            name = None
            try:
                fds = os.scandir(f"/proc/{pid}/fd")
            except OSError:
                continue
            with fds:
                for fd in fds:
                    try:
                        link = os.readlink(fd.path)
                    except OSError:
                        continue
                    if not (link.startswith("socket:[") and link.endswith("]")):
                        continue
                    try:
                        inode = int(link[8:-1])
                    except ValueError:
                        continue
                    if name is None:
                        name = process_name(pid)
                    mapping[inode] = (pid, name)
    return mapping
