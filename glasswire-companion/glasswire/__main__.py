"""Point d'entrée : `python3 -m glasswire <commande>`."""

import sys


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
    from .app import main as run

    return run([sys.argv[0]] + rest if argv is None else rest)


if __name__ == "__main__":
    raise SystemExit(main())
