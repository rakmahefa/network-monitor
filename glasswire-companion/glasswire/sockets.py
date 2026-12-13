"""Octets par socket TCP, sans KDE.

Même mesure que l'interface Rust : les compteurs cumulés du noyau
(`bytes_received` et `bytes_sent` de `tcp_info`) pour chaque socket, puis le
processus propriétaire par `/proc/<pid>/fd`. Ici la lecture passe par `ss`
(paquet iproute2, déjà présent pour `ip`), toujours sans privilèges.

Limites : TCP seulement — l'UDP n'a pas de compteur par socket, donc le QUIC
n'est pas attribué — et une connexion plus courte qu'un relevé disparaît.
"""

import os
import re
import subprocess

INFO = re.compile(r"bytes_sent:(\d+).*bytes_received:(\d+)")
INODE = re.compile(r"ino:(\d+)")


def _loopback(address):
    """Vrai pour 127.0.0.0/8 et ::1 (adresse seule, sans le port)."""
    host = address.rsplit(":", 1)[0]
    return host == "[::1]" or host == "::1" or host.startswith("127.")


def read():
    """[(inode, octets_reçus, octets_envoyés)] des sockets TCP, hors boucle locale."""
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
                found.append((current[0], int(match.group(2)), int(match.group(1))))
                current = None
            continue
        current = None
        fields = line.split()
        if len(fields) < 5:
            continue
        inode = INODE.search(line)
        if not inode:
            continue
        if _loopback(fields[3]) and _loopback(fields[4]):
            continue
        current = (int(inode.group(1)), fields[3], fields[4])
    return found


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
