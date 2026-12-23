# Intégration continue Android

Le portage Android est compilé uniquement dans GitHub Actions. La machine de
développement locale n'installe ni SDK Android, ni NDK, ni Gradle Android.
Le wrapper Gradle (`gradlew`, Gradle 8.7) et le projet racine
(`settings.gradle.kts`, plugins AGP 8.5.2 et Kotlin 2.0.20) sont versionnés
pour exécuter les tests JVM du module `:android`.

## Job `android`

Le job est ajouté dans `.github/workflows/ci.yml`, sur `ubuntu-24.04`.

### Outils

| Outil | Version / source |
| --- | --- |
| JDK | Temurin 17 (`actions/setup-java@v4`) |
| SDK Android | `android-actions/setup-android@v3` |
| Plateforme | `platforms;android-36`, `build-tools;36.0.0`, `platform-tools` |
| NDK | `ndk;28.2.13676358` (exporté via `ANDROID_NDK_HOME`) |
| Gradle | wrapper versionné `./gradlew` (8.7) |
| Rust | stable (`rustup toolchain install stable`, `rustup default stable`) |
| Cibles Rust | `aarch64-linux-android`, `armv7-linux-androideabi`, `i686-linux-android`, `x86_64-linux-android` |
| `cargo-ndk` | `cargo install cargo-ndk --locked` |
| `dx` | binaire Dioxus CLI `v0.7.10` (`dx-x86_64-unknown-linux-gnu.tar.gz`) |

Variables d'environnement utiles :

```text
ANDROID_HOME=/usr/local/lib/android/sdk
ANDROID_SDK_ROOT=/usr/local/lib/android/sdk
ANDROID_NDK_HOME=$ANDROID_HOME/ndk/28.2.13676358
ANDROID_NDK_ROOT=$ANDROID_NDK_HOME
GRADLE_OPTS=-Dorg.gradle.internal.repository.max.retries=5 -Dorg.gradle.internal.repository.initial.backoff=1000
```

### Étapes

1. `actions/checkout@v4`
2. Installation de Java 17.
3. `actions/setup-android@v3` avec `packages: platform-tools` (le paquet
   `tools` de la valeur par défaut n'existe plus dans le dépôt SDK), puis
   `sdkmanager` pour platform-tools, build-tools 36.0.0, platform 36 et NDK r28.
4. Installation de Rust stable avec les quatre cibles Android.
5. Cache Cargo via `Swatinem/rust-cache@v2` (workspace
   `network-monitor-ui`).
6. Installation de `cargo-ndk` et de `dx` v0.7.10.
7. Cache des dépendances Gradle via `actions/cache@v4` (clé
   `gradle-${{ runner.os }}-${{ hashFiles('network-monitor-ui/Cargo.lock', 'android/build.gradle.kts') }}`,
   chemins `~/.gradle/caches/modules-2`, `~/.gradle/caches/jars-9`,
   `~/.gradle/wrapper`). Il évite de retélécharger Maven Central à chaque run.
8. Tests JVM du module Android, exécutés avant la construction de l'APK ; un
   échec fait échouer le job `android` :

```bash
./gradlew :android:test --no-daemon
```

   Le projet racine (`settings.gradle.kts`) inclut `:android` et fixe AGP
   8.5.2 et Kotlin 2.0.20 ; le wrapper télécharge Gradle 8.7.

9. Construction de l'APK release pour arm64, avec réessai borné (3 tentatives)
   pour absorber les `429`/timeouts transitoires du dépôt Maven :

```bash
cd network-monitor-ui
for attempt in 1 2 3; do
  if dx build --platform android --release --target aarch64-linux-android; then
    break
  fi
  [ "$attempt" = 3 ] && exit 1
  echo "::warning::tentative $attempt échouée, nouvel essai"
  sleep $((attempt * 20))
done
```

`GRADLE_OPTS` ajoute aussi des réessais côté Gradle
(`-Dorg.gradle.internal.repository.max.retries=5`,
`-Dorg.gradle.internal.repository.initial.backoff=1000`).

`dx` génère le projet Gradle Android, copie le module `android/` dans
`plugins/networkmonitorplugin`, ajoute la dépendance Gradle et invoque
`assembleDebug` (pas de signature Android configurée). Le build utilise
`--no-default-features --features mobile` pour la feature Cargo `mobile` et le
profil Cargo `release` : `opt-level = "z"`, `lto = true`,
`codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`. Sans `--target`,
`dx` compile pour l'architecture de la machine de CI (`x86_64`), et l'APK
refuse ensuite de s'installer sur un téléphone ARM. L'APK est écrit dans
`target/dx/network-monitor/release/android/app/app/build/outputs/apk/debug/app-debug.apk`
(un dossier `app` dans le dossier `app` du projet Gradle généré).

10. Publication de l'artefact :

```yaml
- uses: actions/upload-artifact@v4
  with:
    name: network-monitor-android-apk
    path: network-monitor-ui/target/dx/**/android/app/app/build/outputs/apk/*/*.apk
    retention-days: 7
```

### Prérequis dans le dépôt

- `network-monitor-ui/Cargo.toml` déclare `default = ["desktop"]`,
  `desktop = ["dioxus/desktop"]`, `mobile = ["dioxus/mobile"]` et ne force
  pas la feature `desktop` sur la dépendance `dioxus`.
- `network-monitor-ui/Cargo.lock` est à jour (`--locked` dans le job `rust`).
- `network-monitor-ui/Dioxus.toml` est valide pour `dx v0.7.10`.
- `android/build.gradle.kts` porte la ligne
  `namespace = "com.networkmonitor.android"` (lue par la macro
  `manganis::ffi` à la compilation Rust).
- `settings.gradle.kts`, `gradlew`, `gradlew.bat` et `gradle/wrapper/` sont
  versionnés pour lancer `./gradlew :android:test` depuis la racine.
- Le module Kotlin ne déclare aucune dépendance AndroidX supplémentaire et
  compile avec `compileSdk = 36`, `buildToolsVersion = "36.0.0"`,
  `minSdk = 24`, `targetSdk = 34` et Java 17. `gradle.properties` contient
  `android.suppressUnsupportedCompileSdk=36` (AGP 8.5.2 est antérieur au SDK
  36 mais compile et teste le module ; les API 36 sont gardées par
  `Build.VERSION.SDK_INT`).

## Vérifications locales sans SDK Android

```bash
# Workflow YAML
python3 - <<'PY'
import yaml
with open(".github/workflows/ci.yml", encoding="utf-8") as f:
    yaml.safe_load(f)
print("CI YAML valide")
PY

# Tests et lint de bureau inchangés
cargo test --locked --manifest-path network-monitor-ui/Cargo.toml
cargo clippy --locked --all-targets --manifest-path network-monitor-ui/Cargo.toml -- -D warnings

# Pont Rust Android (si la cible Rust Android est disponible)
cargo check --locked --target x86_64-linux-android \
  --no-default-features --features mobile --manifest-path network-monitor-ui/Cargo.toml
cargo clippy --locked --target x86_64-linux-android \
  --no-default-features --features mobile --manifest-path network-monitor-ui/Cargo.toml -- -D warnings

# Tests du compagnon Python
cd network-monitor-companion && python3 -m unittest discover -s tests
```

Le module Kotlin peut aussi être compilé de contrôle avec `kotlinc` 2.0.20
contre `android-36` (sans Gradle). Avec le SDK Android (plateforme 36 et
build-tools 36.0.0) et un JDK 17, les tests JVM du module s'exécutent avec
`./gradlew :android:testDebugUnitTest` (sans `--offline` pour télécharger une
première fois `org.json:json:20240303`) ; l'assemblage de l'APK avec Gradle et
le NDK r28 reste fait dans la CI, ce qui est l'objectif du job `android`.
