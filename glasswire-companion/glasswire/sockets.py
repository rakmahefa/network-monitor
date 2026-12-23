"""Octets par socket TCP, sans KDE.

Même mesure que l'interface Rust : les compteurs cumulés du noyau
(`bytes_received` et `bytes_sent` de `tcp_info`) pour chaque socket, puis le
processus propriétaire par `/proc/<pid>/fd`. Ici la lecture passe par `ss`
(paquet iproute2, déjà présent pour `ip`), toujours sans privilèges.

Les adresses locale et distante sont conservées : l'adresse locale permet de
retrouver l'interface réseau de la socket, et l'adresse distante sert à agréger
les octets par IP dans `ip-hours.json`. Ce sont des octets TCP observés, pas
tout le trafic : l'UDP/QUIC, les connexions plus courtes qu'un relevé et les
processus invisibles manquent.

Limites : TCP seulement — l'UDP n'a pas de compteur par socket, donc le QUIC
n'est pas attribué — et une connexion plus courte qu'un relevé disparaît.
"""

import os
import ipaddress
import re
import signal
import subprocess

INFO = re.compile(r"bytes_sent:(\d+).*bytes_received:(\d+)")
INODE = re.compile(r"ino:(\d+)")


def socket_address(text):
    """Adresse d'un champ `ss`, en conservant la zone IPv6 si elle existe."""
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
    if host in ("", "*", "0.0.0.0", "::", "[::]"):
        return ""
    return host


def canonical_peer(address):
    """Adresse distante canonique : zone retirée, IPv4-mapped ramenée en IPv4."""
    host = (address or "").split("%", 1)[0]
    try:
        parsed = ipaddress.ip_address(host)
    except ValueError:
        return host
    if getattr(parsed, "ipv4_mapped", None) is not None:
        parsed = parsed.ipv4_mapped
    return parsed.compressed


def peer_address(text):
    """Adresse distante seule d'un champ `ss`, sans zone IPv6."""
    return canonical_peer(socket_address(text))


def _loopback(address):
    """Vrai pour 127.0.0.0/8 et ::1 (adresse seule, sans le port)."""
    host = (address or "").split("%", 1)[0]
    try:
        parsed = ipaddress.ip_address(host)
    except ValueError:
        try:
            parsed = ipaddress.ip_address(socket_address(address).split("%", 1)[0])
        except ValueError:
            return False
    return parsed.is_loopback


def parse_ss(output):
    """Analyse `ss -tinpH -e` en `(inode, reçu, envoyé, local, distant)`."""
    found = []
    current = None
    for line in (output or "").splitlines():
        if line.startswith(("\t", " ")):
            if current is None:
                continue
            match = INFO.search(line)
            if match:
                inode, local, peer = current
                found.append((inode, int(match.group(2)), int(match.group(1)), local, peer))
                current = None
            continue
        current = None
        fields = line.split()
        if len(fields) < 5:
            continue
        inode = INODE.search(line)
        if not inode:
            continue
        local = socket_address(fields[3])
        peer = peer_address(fields[4])
        if not peer or _loopback(local) or _loopback(peer):
            continue
        current = (int(inode.group(1)), local, peer)
    return found


def read():
    """[(inode, reçu, envoyé, adresse locale, adresse distante)] des sockets TCP."""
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

    return parse_ss(result.stdout)


def by_ip(rows, previous=None):
    """Agrège des relevés par adresse distante.

    `rows` : [(inode, rx, tx, ip)]. Si `previous` est donné (même forme), seuls
    les écarts positifs sont comptés ; sinon les valeurs sont prises telles
    quelles. Une socket sans adresse distante est ignorée.
    """
    before = {}
    if previous:
        for row in previous:
            inode, rx, tx, _ip = row[0], row[1], row[2], row[-1]
            before[inode] = (rx, tx)
    totals = {}
    for row in rows:
        inode, rx, tx, ip = row[0], row[1], row[2], row[-1]
        ip = canonical_peer(ip)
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


def process_uid(pid):
    """UID propriétaire d'un processus, ou None s'il n'existe plus."""
    try:
        return os.stat(f"/proc/{int(pid)}").st_uid
    except (OSError, TypeError, ValueError):
        return None


def stop_process(pid, expected_start=None, uid=None, own_pid=None):
    """Envoie SIGTERM à un processus de l'utilisateur, après vérifications.

    Refuse le PID 1, le démon lui-même, root et les autres UID, ainsi qu'un
    PID réutilisé (date de démarrage différente de `expected_start`).
    Retourne `(ok, message)`.
    """
    try:
        pid = int(pid)
    except (TypeError, ValueError):
        return False, "PID invalide"
    if pid <= 1:
        return False, "arrêt refusé"
    if own_pid is None:
        own_pid = os.getpid()
    if pid == own_pid:
        return False, "arrêt du démon refusé"
    current_uid = os.getuid() if uid is None else uid
    owner_uid = process_uid(pid)
    if owner_uid is None:
        return False, "processus introuvable"
    if owner_uid == 0:
        return False, "processus système refusé"
    if owner_uid != current_uid:
        return False, "processus d'un autre utilisateur"
    if expected_start is not None and start_ticks(pid) != expected_start:
        return False, "processus remplacé"
    try:
        os.kill(pid, signal.SIGTERM)
    except ProcessLookupError:
        return False, "processus introuvable"
    except PermissionError:
        return False, "permission refusée"
    except OSError as error:
        return False, f"arrêt impossible : {error}"
    return True, "arrêt demandé"


def _scan_owners(wanted=None):
    """Parcourt /proc et renvoie {inode: (pid, nom)} pour `wanted` (tous si None)."""
    mapping = {}
    remaining = set(wanted) if wanted is not None else None
    try:
        procs = os.scandir("/proc")
    except OSError:
        return mapping
    with procs:
        for entry in procs:
            if remaining is not None and not remaining:
                break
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
                    if remaining is not None and inode not in remaining:
                        continue
                    if name is None:
                        name = process_name(pid)
                    mapping[inode] = (pid, name)
                    if remaining is not None:
                        remaining.discard(inode)
                        if not remaining:
                            break
    return mapping


def owners(wanted=None, cache=None):
    """{inode de socket: (pid, nom)} pour les processus visibles (même UID).

    `wanted` limite le parcours aux inodes demandés et s'arrête dès qu'ils sont
    tous trouvés ; sans lui, tout /proc est parcouru. `cache`, tenu par
    l'appelant entre deux relevés, évite de reparcourir /proc pour les sockets
    déjà résolues. Un inode introuvable y est mémorisé à `None` : la
    propriété d'une socket ne change pas, et les sockets d'un autre UID
    resteraient invisibles à chaque cycle. Les inodes absents de `wanted` sont
    purgés pour garder une taille bornée.
    """
    if wanted is None:
        mapping = _scan_owners()
        if cache is not None:
            cache.clear()
            cache.update(mapping)
        return mapping
    wanted = set(wanted)
    found = {}
    if cache is not None:
        for inode in wanted:
            owner = cache.get(inode)
            if owner is not None:
                found[inode] = owner
        missing = {inode for inode in wanted if inode not in cache}
    else:
        missing = wanted
    if missing:
        scanned = _scan_owners(missing)
        found.update(scanned)
        if cache is not None:
            cache.update(scanned)
            for inode in missing - scanned.keys():
                cache[inode] = None
    if cache is not None:
        for inode in [key for key in cache if key not in wanted]:
            del cache[inode]
    return found
