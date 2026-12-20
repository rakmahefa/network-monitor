# Documentation Android

Index des documents du portage Android. Le portage est implémenté :
l'interface Rust est partagée avec le bureau, le module Kotlin `android/`
fournit collecte, contrats et actions, et le job CI `android` construit
l'APK (validation finale dans la CI). Voir [`../ANDROID.md`](../ANDROID.md).

- [`PLAN.md`](PLAN.md) — plan de travail, phases et critères d'acceptation ;
- [`ARCHITECTURE.md`](ARCHITECTURE.md) — interface Rust, module Kotlin, pont
  JNI et stockage ;
- [`CONTRATS.md`](CONTRATS.md) — contrats JSON, validations, erreurs et
  actions ;
- [`COLLECTE.md`](COLLECTE.md) — sources de données Android, attribution
  réseau et limites ;
- [`CI.md`](CI.md) — job GitHub Actions et construction de l'APK ;
- [`VALIDATION.md`](VALIDATION.md) — matrice de validation sur appareil et
  vérifications locales.

Vue d'ensemble : [`../ANDROID.md`](../ANDROID.md).
