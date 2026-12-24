# Désinstallation pacman, résumé de bureau et sélection réseau par défaut — analyse et proposition

> Statut : **validé et implémenté** — axes A (désinstallation pacman), B
> (résumé de bureau désactivable) et C (sélection réseau par défaut et libellé
> du résumé) livrés séparément sur `master`, avec tests unitaires Python, Rust
> et JVM Android. Validation réelle restante : paquet pacman sur Arch,
> notifications GNOME/KDE et appareil Android.
> Base d'analyse : `master` @ `b4047e7` (24/12/2026). Investigation statique et
> lecture seule de l'état local ; aucun test destructif (`pacman -R`) n'a été
> lancé et aucun appareil Android n'était connecté. `screenshots/` reste non
> suivi.

## 1. Synthèse

Trois axes indépendants sont investigués ici :

1. **Désinstallation du paquet pacman** : `network-monitor.install` ne définit
   aucun `pre_remove`/`post_remove`. Après `pacman -R`, le service utilisateur
   `network-monitor-alertd.service` peut rester actif jusqu'à la déconnexion ou
   au redémarrage.
2. **Résumé persistant de bureau** : `alertd` crée et remplace indéfiniment une
   notification `notify-send --expire-time=0` sans réglage pour l'éteindre ou
   la retirer. Il faut un opt-out explicite qui supprime aussi la notification
   déjà affichée.
3. **Sélection par défaut de l'Aperçu** : sans choix utilisateur,
   `view.iface = None` et `view.ssid = None` affichent « Toutes les interfaces »
   au lieu du réseau actif. Le même besoin s'applique au libellé du résumé
   (`Wi-Fi :` / `Mobile :`), qui doit refléter le réseau actif (SSID Wi-Fi ou
   `Données mobiles`) et des octets cohérents avec ce libellé.

### Décisions proposées (à confirmer)

| Sujet | Proposition recommandée |
| --- | --- |
| Arrêt à la désinstallation | `pre_remove()` appelle le helper en mode arrêt/désactivation, pendant que le helper et l'unité existent encore ; `post_remove()` optionnel ne fait qu'un `daemon-reload` utilisateur en ligne. |
| Réglage du résumé bureau | `alerts.summary_notification` booléen, défaut `true`, bureau uniquement, indépendant de `alerts.enabled`. Décoché : plus d'envoi, fermeture de la notification existante via `CloseNotification`, `summary_id` remis à 0. |
| Sélection par défaut | Mode automatique par défaut (`auto_network = true`), résolu à chaque collecte : SSID Wi-Fi actif lisible → Wi-Fi/SSID ; sinon réseau mobile actif → interface mobile ; sinon interface matérielle de la route par défaut, puis première interface connue. Un choix explicite désactive l'automatique ; « Toutes les interfaces » reste un choix explicite distinct. |
| Libellé du résumé | La première ligne devient le réseau actif : SSID, `Données mobiles`, `SSID masqué` ou `Hors Wi-Fi`, avec les octets du jour de ce réseau (hors partage). La ligne `Mobile :` n'est conservée que si elle n'est pas déjà la ligne active. |

## 2. Axe A — désinstallation pacman propre

### 2.1 Constat

- `packaging/arch/network-monitor.install` ne contient que `post_install` et
  `post_upgrade`, tous deux via `_restart_alertd` ; aucun `pre_remove` ni
  `post_remove`.
- `packaging/arch/restart-user-service` sait seulement redémarrer un service
  activé, ou l'activer avec `--enable` (utilisé par `post_install`). Il parcourt
  les utilisateurs de `loginctl list-users` (UID ≥ 1000) et appelle
  `runuser -u <user> -- env XDG_RUNTIME_DIR=/run/user/<uid>
  DBUS_SESSION_BUS_ADDRESS=... systemctl --user ...`.
- L'unité est utilisateur : `packaging/arch/network-monitor-alertd.service`,
  `Type=simple`, `ExecStart=/usr/lib/network-monitor/run alertd`,
  `Restart=on-failure`, `WantedBy=default.target`. L'activation crée le lien
  `~/.config/systemd/user/default.target.wants/network-monitor-alertd.service`.
- Les trois `PKGBUILD` (`PKGBUILD`, `PKGBUILD-bin`, `PKGBUILD-nightly`) utilisent
  `install=network-monitor.install` et installent le helper dans
  `/usr/lib/network-monitor/restart-user-service`.
- **Point d'ordre pacman** : `pre_remove` s'exécute avant la suppression des
  fichiers du paquet, donc le helper et l'unité sont encore présents.
  `post_remove` s'exécute après : le helper n'existe plus. Un arrêt qui reposerait
  sur le helper doit donc être dans `pre_remove` ; un `daemon-reload` après
  suppression doit être embarqué dans le scriptlet lui-même (ou être accepté
  comme non nécessaire).
- **Cas d'un service actif mais désactivé** : il faut l'arrêter quand même
  (`is-active`), et désactiver le lien s'il existe (`is-enabled`), sans se
  limiter aux unités « enabled ».
- **Cas des sessions** : `loginctl list-users` couvre les sessions ouvertes. Un
  utilisateur avec linger peut avoir un gestionnaire utilisateur actif sans
  session graphique ; il est plus sûr d'itérer aussi sur les bus existants
  `/run/user/<uid>/bus` (UID ≥ 1000) et de dédupliquer. Un utilisateur sans
  gestionnaire utilisateur en cours ne peut pas avoir de service actif ; son
  éventuel lien résiduel pourra rester inerte après suppression de l'unité.

### 2.2 Proposition

1. **Étendre `packaging/arch/restart-user-service`** avec un mode
   `--disable` (nom interne indicatif ; ce n'est plus seulement un redémarrage,
   mais le chemin existant évite d'ajouter un fichier et de casser les appels des
   paquets déjà installés) :
   - parcourir les utilisateurs actifs (union `loginctl list-users` et
     `/run/user/[0-9]*` avec un bus et un utilisateur valide, sans doublon) ;
   - pour chacun, `daemon-reload`, puis arrêter si actif et désactiver si activé
     (`systemctl --user stop` puis `disable`, ou `disable --now` avec repli) ;
   - ne jamais faire échouer l'opération globale à cause d'un utilisateur
     (messages sur stderr, `|| true` dans le scriptlet) ;
   - rapporter honnêtement le nombre de services arrêtés/désactivés ou l'absence
     de session concernée.
2. **Ajouter `pre_remove()` à `network-monitor.install`** :
   - appeler `/usr/lib/network-monitor/restart-user-service --disable || true` ;
   - c'est le moment où le helper et l'unité sont encore installés ; l'action se
     produit avant que pacman ne supprime `/usr/lib/network-monitor/run` et
     l'unité, donc `systemctl --user stop` arrête le PID proprement et
     `Restart=on-failure` ne peut pas relancer le démon ;
   - ne pas tuer de PID à la main.
3. **Optionnel mais recommandé : `post_remove()` minimal** pour oublier l'unité
   supprimée dans les gestionnaires utilisateur encore actifs :
   - boucle autonome dans le scriptlet (sans appeler le helper supprimé) avec
     `runuser`/`systemctl --user daemon-reload` ;
   - aucun arrêt supplémentaire ici : le service est déjà arrêté et désactivé
     par `pre_remove`. Cette étape n'est pas nécessaire pour satisfaire « plus
     de service actif », mais évite qu'un gestionnaire garde une unité inactive
     en cache jusqu'à son prochain rechargement.
4. **Ne pas toucher au flux de mise à jour** : `post_upgrade` continue de
   redémarrer un service activé. `pre_remove` n'est appelé que lors d'une vraie
   suppression (y compris remplacement par conflit) ; dans ce dernier cas,
   `post_install` réactive ensuite le service du nouveau paquet.
5. **Limite assumée** : ce mécanisme ne concerne que le paquet pacman. Une
   installation locale via `network-monitor-companion/install.sh` n'a pas de
   désinstalleur et n'est pas modifiée par ce lot.

### 2.3 Tâches

- [x] **RM-1** : ajouter le mode `--disable` à `restart-user-service` (arrêt
  actif + désactivation + `daemon-reload`, union des sessions/lingers).
- [x] **RM-2** : ajouter `pre_remove()` à `network-monitor.install` appelant le
  helper en mode `--disable`.
- [x] **RM-3** : ajouter le `daemon-reload` post-suppression autonome (ou
  documenter explicitement pourquoi il est omis).
- [x] **RM-4** : vérifier les trois `PKGBUILD` et le workflow de release : le
  helper et le scriptlet sont déjà copiés/installés, aucun autre changement
  d'empaquetage requis.
- [x] **RM-5** : mettre à jour le README (désinstallation : le service est
  arrêté et désactivé) et les commentaires du scriptlet/helper.

### 2.4 Validation prévue

- `sh -n packaging/arch/restart-user-service` et `sh -n
  packaging/arch/network-monitor.install`.
- Test réel sur Arch (ou VM jetable), avec le paquet nightly installé :
  1. service actif et activé → `sudo pacman -R network-monitor-nightly` →
     `systemctl --user is-active` = `inactive`, `is-enabled` = `disabled`,
     aucun processus `network_monitor alertd` restant, lien
     `default.target.wants` disparu, sortie de pacman sans erreur ;
  2. service actif mais désactivé → arrêté aussi ;
  3. deux sessions utilisateur → les deux services sont arrêtés ;
  4. réinstallation → `post_install` réactive et démarre bien le service ;
  5. mise à jour par paquet (`pacman -U` ou upgrade) → le service reste actif
     et redémarre (pas de `pre_remove` sur upgrade).

## 3. Axe B — rendre le résumé persistant de bureau désactivable

### 3.1 Constat

- `alertd._publish_prefs()` et la boucle `tick()` (toutes les
  `prefs.QUOTA_SAVE_SECONDS`, soit 60 s) appellent `_update_summary(doc)`, qui
  lance `_send_summary(body)` dans un fil.
- `_send_summary()` exécute `notify-send --app-name=Network Monitor
  --icon=network-monitor --urgency=low --expire-time=0 --print-id
  [--replace-id=<summary_id>] "Données utilisées aujourd'hui" <body>`.
  L'identifiant est mémorisé dans `notify-state.json` (`summary_id`).
- `alerts.enabled` ne coupe pas ce résumé : `_publish_prefs()` l'appelle même
  quand les alertes sont désactivées. Il n'existe aucun réglage pour le
  supprimer.
- `clear_quota_notifications()` sait déjà fermer des notifications via
  `gdbus call --session ... org.freedesktop.Notifications.CloseNotification`,
  mais uniquement pour les alertes de quota en mémoire ; le résumé n'a pas
  d'équivalent.
- Android n'est pas concerné par le même mécanisme : le résumé `ongoing` y est
  la notification de premier plan du service opt-in « Suivi continu »
  (`MonitorService`, `Alerts.continuous`). Le réglage proposé est donc
  **bureau uniquement** et ne doit pas être présenté comme un moyen de masquer
  la notification de service Android.

### 3.2 Proposition

1. **Nouveau réglage `alerts.summary_notification`** (nom indicatif à valider) :
   - booléen, défaut `true` pour ne rien changer aux configurations existantes ;
   - bureau uniquement, indépendant de `alerts.enabled` (le résumé reste
     affiché si seules les alertes de pic/nouvelle appli sont coupées, et le
     désactiver ne coupe pas les alertes) ;
   - absent d'une ancienne configuration = `true` (rétrocompatibilité).
2. **Propagation côté compagnon Python** :
   - `config.DEFAULTS["alerts"]["summary_notification"] = True` ;
   - `actions.read_state()` expose le champ ;
   - `actions.validate()` l'accepte comme booléen, avec défaut `true` s'il est
     absent, et `save_settings()` l'écrit dans `config.json` ;
   - `alertd._update_summary()` consulte le réglage à chaque mise à jour.
3. **Suppression réelle à la désactivation** :
   - quand le réglage passe à `false` (rechargement de configuration par
     `_reload_config`/`_publish_prefs`, ou démarrage du démon avec la valeur
     déjà fausse), ne plus appeler `notify-send` ;
   - si `notify-state.json` contient un `summary_id > 0`, appeler
     `CloseNotification` sur cet identifiant (même mécanisme `gdbus` que
     `clear_quota_notifications`, idéalement via un helper commun), puis remettre
     `summary_id` à 0 et sauvegarder l'état ;
   - si le serveur de notifications ignore `CloseNotification`, la limite est
     explicite : plus aucune nouvelle version n'est créée, mais la notification
     déjà affichée peut rester jusqu'à sa fermeture manuelle. Ne pas promettre
     mieux que ce que D-Bus permet.
4. **Éviter la course avec le fil d'envoi** : `_send_summary` s'exécute dans un
   fil après `_update_summary`. Si le réglage est coupé pendant qu'un
   `notify-send` est en cours, le résultat ne doit pas réenregistrer un
   nouveau `summary_id` et laisser une notification orpheline. Prévoir un jeton
   de génération ou une vérification sous verrou après le retour de
   `notify-send` : si le réglage est désactivé, fermer l'identifiant tout juste
   créé et ne pas le sauvegarder.
5. **Réactivation** : au prochain tick/réglage enregistré, `_update_summary`
   recrée un résumé (sans `--replace-id` puisque l'ancien a été fermé et remis
   à 0), puis reprend les mises à jour normales.
6. **Interface Rust** :
   - ajouter `summary_notification: bool` à `alerts::Settings` (défaut `true`,
     sérialisation JSON et lecture `config.json` avec défaut `true`) ;
   - afficher un bouton à bascule dans l'onglet Alertes **sur bureau
     uniquement** (`if !cfg!(target_os = "android")`), style des puces
     existantes : par exemple « Résumé persistant : oui/non », avec une
     infobulle expliquant qu'il s'agit de la notification de bureau qui se met
     à jour chaque minute ;
   - le formulaire envoie le réglage via `alerts --save` comme les autres.
   - côté Android, le champ peut rester absent du formulaire ; la valeur par
     défaut des types Rust (`#[serde(default)]`) et de `alerts::Settings`
     garantit la compatibilité du snapshot/settings.
7. **Documentation** : mettre à jour `docs/android/CONTRATS.md` (exemple
   `config.json`, règles de `alerts --save`, note « bureau uniquement ») et le
   README si les réglages d'alertes y sont présentés.

### 3.3 Tâches

- [x] **NS-1** : ajouter `summary_notification` à `config.py`, `actions.py`
  (`read_state`, `validate`, `save_settings`) et aux tests Python.
- [x] **NS-2** : implémenter la fermeture/remise à zéro du résumé dans
  `alertd.py` (helper de fermeture commun avec les alertes de quota, verrou et
  protection contre le fil en vol).
- [x] **NS-3** : ajouter le champ à `alerts::Settings` (Rust) et le bouton
  bascule bureau dans `main.rs`.
- [x] **NS-4** : tester `alerts.validate` (absent → `true`, `false` conservé),
  `actions.read_state`, et le cycle `alertd` désactivation → fermeture →
  réactivation → recréation.
- [x] **NS-5** : vérifier qu'un `notify-send` en échec ou un `gdbus` absent ne
  bloque pas la boucle d'alertes (meilleur effort, journal d'erreur court).
- [x] **NS-6** : mettre à jour la documentation du contrat de configuration.

## 4. Axe C — sélection réseau par défaut et libellé du résumé

### 4.1 Constat

- **Aperçu** : `View` porte `iface: Option<String>` et `ssid: Option<String>`.
  Dans `data.rs` (bureau) et `AndroidCollector.kt` :
  - `only = view.iface…` ; si `None`, aucun filtre d'interface n'est appliqué et
    `iface_selected = false` ;
  - `ssid` est validé contre `traffic_store.wifi_ssid_labels()` ; s'il est
    présent, `ssid_selected = true` et les vues SSID sont produites ;
  - le bouton affiche `Wi‑Fi · {ssid}` si un SSID est choisi, sinon
    « Toutes les interfaces » si `iface_selected == false`, sinon le libellé de
    l'interface.
- **Conséquence** : au démarrage, l'utilisateur voit « Toutes les interfaces »
  même quand une connexion Wi-Fi ou mobile précise est active. `None/None` sert
  aussi bien de valeur par défaut que de choix explicite « Toutes les
  interfaces » : il faut distinguer les deux.
- **Sources disponibles** :
  - bureau : `live-rate.json` expose `interfaces[].ssid` et `read_live()` les
    champs `LiveIface { name, ssid }` ; `ssid.json` expose
    `current { ssid, interface }` ; la route par défaut est lisible via
    `ip -o -4 route show default` (déjà utilisée par `primary_interface`) ;
  - Android : `NetworkUtil.currentState(context)` expose déjà
    `NetworkState(activeIface, transport, ssid, wifiIface)` avec
    `TRANSPORT_WIFI`, `TRANSPORT_CELLULAR`, `TRANSPORT_ETHERNET`,
    `TRANSPORT_VPN` ; `NetworkUtil.labelFor` mappe déjà une interface mobile
    active vers `SsidTraffic.DONNEES_MOBILES` (`Données mobiles`), et une
    interface Wi-Fi active vers le SSID ou `SSID masqué` ;
  - les préfixes mobiles existants sont `wwan`, `rmnet`, `pdp`, `ppp`, `ccmni`,
    `seth` (`ssid_traffic.MOBILE_PREFIXES`, `NetworkUtil.isMobileName`).
- **Libellé actuel du résumé** : `quota_notify.summary_body()` (bureau) et
  `Alerts.summaryBody()` (Kotlin) produisent :
  `Mobile : …`, `Wi-Fi : …`, `Partage Wi-Fi : …`, `Quota : …`,
  `Dernier relevé : …`. Le texte exact actuel est `Wi-Fi :` (tiret ASCII), pas
  `[Wifi :]`.
- **Piège de vocabulaire** : dans les deux implémentations, la valeur affichée
  sur `Wi-Fi :` additionne **tout ce qui n'est pas `NET_MOBILE`**, donc aussi
  `SSID masqué` et `Hors Wi-Fi` (Ethernet comprise). Renommer seulement cette
  ligne en SSID ou `Données mobiles` sans recalculer les octets afficherait un
  libellé faux.

### 4.2 Modèle de sélection proposé

1. **Distinguer automatique et choix explicite** :
   - ajouter au `View` Rust et au `ViewState` Kotlin un indicateur
     `auto_network` / `autoNetwork`, valeur par défaut `true` ;
   - en mode automatique, ignorer les champs `iface`/`ssid` de la vue et
     résoudre la sélection à chaque collecte ; le snapshot expose le résultat
     résolu dans les champs existants (`iface`, `iface_selected`, `ssid`,
     `ssid_selected`, `ssid_name`), donc l'interface n'a pas de nouveau contrat
     de rendu à gérer côté filtres ;
   - tout clic explicite (interface, SSID, « Toutes les interfaces ») met
     `auto_network = false` et conserve le comportement actuel ;
   - ajouter dans le menu un choix **« Réseau actif (automatique) »** qui remet
     `auto_network = true` et vide les filtres explicites. Sans ce retour, un
     utilisateur qui a cliqué une fois ne pourrait plus revenir au défaut
     automatique.
2. **Algorithme de résolution automatique** (commun aux deux plateformes) :

| Priorité | Situation active | Filtre résolu | Libellé du bouton |
| --- | --- | --- | --- |
| 1 | Wi-Fi actif, SSID lisible et présent dans les libellés SSID du magasin de trafic | filtre SSID (`ssid_selected = true`) | `Wi‑Fi · {SSID}` |
| 2 | Wi-Fi actif, SSID lisible mais pas encore dans le magasin de trafic (aucun octet mesuré) | interface Wi-Fi matérielle si connue, sinon repli ci-dessous | libellé d'interface (SSID ou `SSID masqué` selon la source) |
| 3 | Mobile actif (transport cellulaire Android, ou interface de route par défaut à préfixe mobile bureau) | interface mobile matérielle active si connue | `Données mobiles` (nom brut en secours si collision) |
| 4 | Aucun Wi-Fi/mobile actif identifiable (Ethernet, VPN, inconnu) | interface matérielle de la route par défaut si elle est dans `ifaces` | libellé de l'interface |
| 5 | Interface de route inconnue ou absente de `ifaces` | première interface connue | son libellé |
| 6 | Aucune interface du tout | aucune sélection (`iface_selected = false`) | « Toutes les interfaces » |

   - Le mode automatique est recalculé à chaque snapshot : un passage
     Wi-Fi → mobile déplace automatiquement le filtre. Un choix explicite reste
     stable jusqu'à ce que l'utilisateur choisisse « Réseau actif ».
   - La règle d'affichage mobile `Données mobiles` doit aussi exister pour
     l'interface de bureau : le snapshot bureau peut remplir `iface_labels` pour
     les noms à préfixe mobile, avec la même logique de collision que
     `iface_display` (`Données mobiles (wwan0)` si plusieurs interfaces ont le
     même libellé).
   - Si un SSID Wi-Fi est lisible mais refusé par le magasin, ne pas forcer
     `ssid_selected = true` avec une liste vide : mieux vaut afficher l'interface
     matérielle et laisser le SSID apparaître dans le menu dès qu'il est mesuré.
3. **Bureau (`data.rs`, `main.rs`)** :
   - lire l'interface active par défaut (`ip route show default`, avec repli sur
     le comportement actuel de `primary_interface`) et le SSID actif à partir
     de `live.interfaces` (nom d'interface correspondant à la route) ou de
     `ssid.json.current` ; ne considérer un SSID que si son interface
     correspond au réseau actif ;
   - calculer la sélection avant `only` et `selected_ssid` ;
   - exposer éventuellement `auto_network` dans le snapshot si l'on veut
     afficher un repère « auto » dans le menu ; a minima, le libellé du bouton
     et le filtrage suffisent ;
   - menu : « Réseau actif (automatique) », « Toutes les interfaces », puis
     interfaces et section « Par Wi‑Fi (SSID) » ; les clics mettent à jour
     `auto_network` comme décrit ci-dessus.
4. **Android (`NetworkMonitorPlugin.kt`, `AndroidCollector.kt`, `android.rs`)** :
   - sérialiser `auto_network` dans le JSON de vue Rust → Kotlin ; dans
     `parseView`, champ absent = `true` pour compatibilité ;
   - utiliser le `NetworkState` déjà calculé dans `buildSnapshot` pour résoudre
     le filtre avant `only` et `selectedSsid` (`activeIface`, `transport`,
     `ssid`, `wifiIface`, `NetworkUtil.isMobileName`) ;
   - `MonitorService` appelle `collect(ViewState(), ...)` : le défaut
     automatique s'applique aussi, sans changement d'API ;
   - conserver les tests JVM existants et ajouter des tests purs sur la
     résolution (Wi-Fi/SSID, SSID inconnu, mobile, Ethernet, repli, explicite).
5. **JNI / compatibilité** : le pont transmet actuellement `day_offset`,
   `iface`, `ssid`, `apps_period`, `selected_bin`, `page`. Ajouter
   `auto_network` dans `data.rs`/`android.rs`/`NetworkMonitorPlugin.kt` ; les
   snapshots dégradés et `ViewState()` par défaut restent valides.

### 4.3 Libellé du résumé (même logique)

Dans `quota_notify.summary_body()` et `Alerts.summaryBody()`, remplacer la
ligne fixe `Wi-Fi :` par une ligne **réseau actif** dont le libellé et les
octets correspondent au même réseau :

| Réseau actif | Libellé de la ligne réseau | Octets affichés | Ligne `Mobile :` |
| --- | --- | --- | --- |
| Wi-Fi avec SSID lisible | `{SSID}` | total du jour attribué à ce SSID, hors interfaces de partage | conservée |
| Wi-Fi actif sans SSID lisible | `SSID masqué` | total du jour de ce libellé | conservée |
| Mobile actif | `Données mobiles` | total `NET_MOBILE` du jour | **fusionnée** (ne pas répéter le même total) |
| Ethernet / autre / aucun réseau actif | `Hors Wi-Fi` | total du jour `Hors Wi-Fi` | conservée |

- Ordre proposé : la ligne réseau actif en **première ligne** du corps, puis
  `Mobile :` si elle est distincte, puis `Partage Wi-Fi`, `Quota`, `Dernier
  relevé`. Ainsi la notification Android repliée (`setContentText` = première
  ligne) affiche le réseau actif, et le bureau affiche le même premier repère.
- Les octets proviennent du même magasin que les totaux actuels
  (`traffic_store` / `TrafficStore`), avec la même exclusion des interfaces de
  partage Wi-Fi actif. Laisser `Partage Wi-Fi` inchangé, y compris
  `indisponible`.
- Côté bureau, `alertd` récupère le réseau actif via `lan` (SSID/interface
  courants + interface de route par défaut) et calcule les totaux par libellé
  dans `_today_network_totals` (actuellement il additionne tout le non-mobile
  dans `wifi`). Éviter un surcoût de sous-processus : réutiliser le SSID déjà
  rafraîchi par `_current_ssid()` ou relire au rythme de `_update_summary`
  (60 s).
- Côté Android, passer le `NetworkState` (ou le libellé réseau résolu) et les
  octets par libellé à `Alerts.updateSummary`/`buildSummary` ; mettre à jour
  `ongoingNotification()` qui lit directement `TrafficStore` et
  `NetworkUtil.currentState`.
- Mettre à jour les tests de format Python (`test_quota_notify.py`) et Kotlin
  (`AlertsQuotaTest.kt`) pour les quatre cas, ainsi que
  `docs/android/CONTRATS.md` (schéma du corps du résumé).
- **Décision à confirmer** : la proposition ci-dessus remplace la vue
  « Mobile + Wi-Fi agrégé » par « réseau actif + Mobile ». Si l'on préfère
  conserver les deux totaux de catégorie coûte que coûte, il faudra accepter
  un doublon quand le réseau actif est mobile, ou afficher une ligne
  supplémentaire ; ce n'est pas recommandé pour une notification compacte.

### 4.4 Tâches

- [x] **AS-1** : ajouter `auto_network` à `View`/`ViewState` et au pont JNI,
  avec défaut `true`.
- [x] **AS-2** : implémenter la résolution automatique pure côté bureau et
  Android (route par défaut, SSID, mobile, repli interface, libellé
  `Données mobiles`) et l'utiliser avant les filtres.
- [x] **AS-3** : adapter le menu et le libellé du bouton dans `main.rs`
  (« Réseau actif (automatique) », « Toutes les interfaces », interfaces, SSID).
- [x] **AS-4** : tests unitaires Rust et JVM de la résolution (tous les cas du
  tableau §4.2).
- [x] **RL-1** : calculer le libellé et les octets du réseau actif côté Python
  et Kotlin, adapter `summary_body`/`summaryBody` et la première ligne.
- [x] **RL-2** : mettre à jour les tests de format et la documentation du
  contrat.
- [x] **RL-3** : vérifier que le résumé et la sélection utilisent bien la même
  priorité (SSID → mobile → hors Wi-Fi / interface) sur les deux plateformes.

## 5. Phasage proposé

1. **Phase 0 — validation de cette proposition** : trancher les points §6.
2. **Phase 1 — pacman** (`RM-*`) : indépendant, faible risque, testable sans
   toucher à l'UI ni aux contrats.
3. **Phase 2 — réglage du résumé bureau** (`NS-*`) : contrat `config.json`,
   compagnon, UI, fermeture de notification.
4. **Phase 3 — sélection automatique** (`AS-*`) : modèle de vue, collecteurs
   bureau/Android, menu, tests.
5. **Phase 4 — libellé du résumé** (`RL-*`) : réutilise la résolution de la
   phase 3 ; mise à jour des tests et de la documentation.
6. **Phase 5 — validation réelle** : paquet pacman sur Arch, notifications
   GNOME/KDE, Android si un appareil est disponible.

Chaque phase est livrable séparément ; ne pas mélanger la phase 1 avec les
changements de contrat de la phase 2/3 dans un même commit.

## 6. Points à valider avant de coder

1. **Helper pacman** : étendre `restart-user-service` avec `--disable`
   (recommandé) ou dupliquer la boucle dans le scriptlet ? Faut-il le
   `daemon-reload` post-suppression de `post_remove` ?
2. **Nom et portée du réglage** : `alerts.summary_notification` (recommandé)
   contre `alerts.desktop_summary` ; défaut `true` ; bureau uniquement ;
   indépendant de `alerts.enabled` ; comportement si `gdbus`/`CloseNotification`
   n'est pas disponible.
3. **Mode automatique** : booléen `auto_network` (recommandé, diff minimal) ou
   énumération explicite `Auto | All | Iface | Ssid` ? Ajout du menu « Réseau
   actif (automatique) » ?
4. **Règle de repli** : interface de la route par défaut puis première
   interface connue ; que faire si la route par défaut est un VPN ou si le SSID
   Wi-Fi est lisible mais absent de `traffic_store` (proposition : interface
   matérielle) ?
5. **Libellé du résumé** : valider la fusion de `Mobile :` avec `Données
   mobiles` quand le mobile est actif, et les libellés `SSID masqué` /
   `Hors Wi-Fi` pour les cas sans SSID/Ethernet.
6. **Parité Android** : appliquer bien la même logique de sélection et de
   libellé sur Android (recommandé) même si le réglage de désactivation du
   résumé persistant est réservé au bureau ?

## 7. Followup (après implémentation)

- **Tests automatisés** :
  - `cd network-monitor-companion && python3 -m unittest discover -s tests`
    (réglages, fermeture du résumé, libellé réseau actif) ;
  - `cd network-monitor-ui && cargo test` (`alerts::Settings`, résolution
    automatique, snapshots) ;
  - tests JVM Android via le job CI / `./gradlew` (format du résumé et
    résolution réseau) ;
  - `sh -n` sur les scripts d'empaquetage ; test réel de désinstallation pacman
    dans une VM/session jetable.
- **Validation bureau réelle** :
  - désinstaller/réinstaller le paquet nightly et vérifier l'arrêt sans reboot ;
  - couper/réactiver le résumé dans l'onglet Alertes sur GNOME et KDE, vérifier
    la fermeture de la notification déjà affichée ;
  - sur Wi-Fi (SSID `MANOA_5G` ou un SSID de test), mobile/Ethernet si
    disponible, vérifier la ligne active du résumé et le libellé du bouton.
- **Validation Android réelle** (si appareil disponible) :
  - Wi-Fi avec SSID lisible, Wi-Fi permission refusée (`SSID masqué`), données
    mobiles, Ethernet, changement de réseau en cours d'application ;
  - vérifier que « Toutes les interfaces » reste sélectionnable et que le
    retour « Réseau actif » fonctionne ;
  - vérifier la notification repliée (`setContentText`) et dépliée
    (`BigTextStyle`) avec le nouveau libellé.
- **Documentation** : `README.md`, `docs/android/CONTRATS.md`,
  éventuellement `docs/ANDROID.md` et cette proposition mise à jour avec les
  cases cochées et les limites réellement vérifiées.
- **Limites connues à surveiller** : `CloseNotification` dépend du serveur de
  notifications ; `iw`/`nmcli` absents sur Linux empêchent de lire le SSID ;
  le SSID Android peut être masqué sans permission ; `live-rate.json` peut être
  périmé si `alertd` est arrêté (le repli matériel doit rester disponible).

## 8. Références vérifiées

- `packaging/arch/network-monitor.install`,
  `packaging/arch/restart-user-service`,
  `packaging/arch/network-monitor-alertd.service`,
  `packaging/arch/PKGBUILD`, `PKGBUILD-bin`, `PKGBUILD-nightly`.
- `network-monitor-companion/network_monitor/alertd.py` (`_reload_config`,
  `_publish_prefs`, `_update_summary`, `_send_summary`,
  `_today_network_totals`, `clear_quota_notifications`).
- `network-monitor-companion/network_monitor/quota_notify.py` (`summary_body`,
  `STATE_VERSION`, `notify-state.json`).
- `network-monitor-companion/network_monitor/config.py`,
  `actions.py`, `lan.py` (`current_ssid`, `wireless_interfaces`, `gateway`),
  `ssid_traffic.py` (`MOBILE_PREFIXES`, `DONNEES_MOBILES`).
- `network-monitor-ui/src/data.rs` (`View`, `Snapshot`, `collect`,
  `read_live`, `primary_interface`, `iface_selected`, `ssid_selected`,
  `ssid_name`, `ssid_networks`), `src/main.rs` (sélecteur d'interface/SSID,
  `iface_button_label`, onglet Alertes), `src/alerts.rs`,
  `src/android.rs`, `src/traffic_store.rs`.
- `android/src/main/kotlin/com/networkmonitor/android/AndroidCollector.kt`
  (`ViewState`, `buildSnapshot`, `only`, `selectedSsid`, `iface_selected`,
  `iface_labels`, `todayNetworkTotals`),
  `NetworkMonitorPlugin.kt`, `NetworkUtil.kt` (`NetworkState`, `labelFor`),
  `Alerts.kt` (`summaryBody`, `buildSummary`, `updateSummary`,
  `ongoingNotification`), `SsidTraffic.kt`, `TrafficStore.kt`,
  `AndroidActions.kt`, `ContractStore.kt`, `MonitorService.kt`.
- Tests : `network-monitor-companion/tests/test_quota_notify.py`,
  `test_alertd.py`, `test_lan.py` ; `android/src/test/kotlin/.../
  AlertsQuotaTest.kt` ; `network-monitor-ui/src/alerts.rs` et `data.rs`.
- Documentation existante : `docs/PROPOSITION-pastille-notification-et-periode.md`,
  `docs/ANALYSE-partage-wifi-et-notifications.md`,
  `docs/android/CONTRATS.md`, `docs/android/COLLECTE.md`, `README.md`.
