"""Notifications de bureau : arguments `notify-send` communs.

`notify-send` parle à `org.freedesktop.Notifications`, donc au serveur de
notifications de Plasma Mobile comme à celui de GNOME. Le hint
`desktop-entry` est ce qui rattache la notification à
`network-monitor.desktop` : Plasma y lit l'icône de l'application, regroupe
ses notifications dans l'historique et expose ses réglages par application.
Sans ce hint, la notification s'affiche sous un nom libre, avec l'icône de
repli, et l'utilisateur ne peut pas régler son comportement.
"""

import shutil

APP_NAME = "Network Monitor"
DESKTOP_ENTRY = "network-monitor"
ICON = "network-monitor"


def available():
    """Vrai quand `notify-send` est installé (paquet `libnotify`)."""
    return shutil.which("notify-send") is not None


def missing_reason():
    """Message actionnable quand `notify-send` manque."""
    return "notifications indisponibles : installez libnotify, qui fournit notify-send"


def base_argv(icon=ICON, urgency="normal"):
    """Préfixe commun : nom, icône, urgence et entrée de bureau."""
    return [
        "notify-send",
        f"--app-name={APP_NAME}",
        f"--icon={icon}",
        f"--urgency={urgency}",
        f"--hint=string:desktop-entry:{DESKTOP_ENTRY}",
    ]
