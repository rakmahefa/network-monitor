"""Version en terminal des mêmes données (utile pour tester sans interface)."""

import argparse
import json
import sys

from . import contract, devices as devices_doc, lan, vnstat_history
from .util import fmt_bytes


def history_cmd(argv=None):
    parser = argparse.ArgumentParser(prog="glasswire-companion history")
    parser.add_argument("--days", type=int, default=10, help="nombre de jours à afficher")
    parser.add_argument("--months", type=int, default=6, help="nombre de mois à afficher")
    args = parser.parse_args(argv)

    try:
        data = vnstat_history.history(days=args.days, months=args.months)
    except vnstat_history.VnstatError as error:
        print(f"vnstat : {error}")
        return 1

    print(f"Interfaces : {', '.join(data['interfaces']) or '—'}\n")
    print(f"{'Jour':<12}{'Reçu':>12}{'Envoyé':>12}{'Total':>12}")
    for row in data["days"]:
        print(
            f"{row['label']:<12}{fmt_bytes(row['rx']):>12}{fmt_bytes(row['tx']):>12}"
            f"{fmt_bytes(row['rx'] + row['tx']):>12}"
        )
    print(f"\n{'Mois':<12}{'Reçu':>12}{'Envoyé':>12}{'Total':>12}")
    for row in data["months"]:
        print(
            f"{row['label']:<12}{fmt_bytes(row['rx']):>12}{fmt_bytes(row['tx']):>12}"
            f"{fmt_bytes(row['rx'] + row['tx']):>12}"
        )
    return 0


def devices_cmd(argv=None):
    parser = argparse.ArgumentParser(prog="glasswire-companion devices")
    parser.add_argument("--scan", action="store_true", help="lance un balayage nmap du réseau local")
    parser.add_argument("--json", action="store_true", help="écrit le document JSON sur la sortie")
    parser.add_argument(
        "--write",
        action="store_true",
        help="écrit aussi devices.json dans le répertoire d'état",
    )
    args = parser.parse_args(argv)

    devices = lan.discover_merged() if args.scan else lan.neighbors()
    ssid, ssid_interface = lan.current_ssid()
    doc = devices_doc.build(devices, ssid, ssid_interface)
    if args.write:
        contract.atomic_write(devices_doc.DEVICES_FILE, doc)
    if args.json:
        json.dump(doc, sys.stdout, ensure_ascii=False)
        sys.stdout.write("\n")
        return 0

    if not devices:
        print("Aucun voisin dans la table ARP.")
        return 0
    print(f"{'Nom':<24}{'Adresse':<18}{'MAC':<20}{'Interface':<12}{'État':<12}Rôle")
    for device in devices:
        print(
            f"{device['name'][:23]:<24}{device['ip']:<18}{(device['mac'] or '—'):<20}"
            f"{(device['interface'] or '—'):<12}{device['state']:<12}{device['role']}"
        )
    return 0
