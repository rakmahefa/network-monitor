"""Point d'entrée : `python3 -m network_monitor <commande>`.

La fenêtre PySide a été retirée : Network Monitor (Dioxus) est l'interface
principale. Le compagnon garde la collecte, le démon d'alertes et les commandes
utiles (`alertd`, `history`, `devices`, `alerts`, `tracking`, `quota`, `ssid`).
"""

import os
import shutil
import sys


def open_ui(rest=None):
    """Ouvre Network Monitor si le binaire est installé, sinon explique."""
    binary = shutil.which("network-monitor")
    if binary:
        os.execv(binary, [binary] + list(rest or []))
    print(
        "La fenêtre Graphique du compagnon (PySide) n'est plus fournie.\n"
        "Lancez l'interface principale : network-monitor\n"
        "Autres commandes : network-monitor-companion alertd | history | devices | alerts | tracking | quota | ssid",
        file=sys.stderr,
    )
    return 1


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    command = args[0] if args and not args[0].startswith("-") else "app"
    rest = args[1:] if args and not args[0].startswith("-") else args

    if command == "alertd":
        from .alertd import main as run

        return run(rest)
    if command == "history":
        from .cli import history_cmd

        return history_cmd(rest)
    if command == "devices":
        from .cli import devices_cmd

        return devices_cmd(rest)
    if command == "alerts":
        from .actions import main as run

        return run(rest)
    if command in ("tracking", "quota"):
        from .prefs import main as run

        return run(command, rest)
    if command == "ssid":
        from .ssid_traffic import main as run

        return run(rest)
    return open_ui(rest)


if __name__ == "__main__":
    raise SystemExit(main())
