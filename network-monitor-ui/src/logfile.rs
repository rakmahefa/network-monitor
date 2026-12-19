//! Journal de diagnostic Android dans `Download/networkmonitor-*.log`.
//!
//! Sur Android, les lignes passent par `NetworkMonitorLog.write` (Kotlin),
//! qui choisit le fichier et l'écrit tout de suite. Sur les autres systèmes,
//! toutes les fonctions ne font rien.

#[cfg(target_os = "android")]
pub fn init() {
    install_panic_hook();
    write("INFO", "rust", "module de journal Android actif");
}

#[cfg(not(target_os = "android"))]
pub fn init() {}

#[cfg(target_os = "android")]
pub fn info(scope: &str, message: &str) {
    write("INFO", scope, message);
}

#[cfg(not(target_os = "android"))]
pub fn info(_scope: &str, _message: &str) {}

#[cfg(target_os = "android")]
pub fn error(scope: &str, message: &str) {
    write("ERROR", scope, message);
}

#[cfg(not(target_os = "android"))]
pub fn error(_scope: &str, _message: &str) {}

#[cfg(target_os = "android")]
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|place| format!("{}:{}:{}", place.file(), place.line(), place.column()))
            .unwrap_or_else(|| "?".to_string());
        let message = if let Some(text) = info.payload().downcast_ref::<&str>() {
            (*text).to_string()
        } else if let Some(text) = info.payload().downcast_ref::<String>() {
            text.clone()
        } else {
            "panique sans message".to_string()
        };
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        write(
            "PANIC",
            "rust",
            &format!("panique à {location} : {message}\n{backtrace}"),
        );
        previous(info);
    }));
}

#[cfg(target_os = "android")]
fn write(level: &str, scope: &str, message: &str) {
    use manganis::jni::objects::{JClass, JValue};
    let text = format!("{scope}: {message}");
    let _ = manganis::android::with_activity(|env, activity| {
        let created = (|| -> Option<()> {
            let loader = env
                .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
                .ok()?
                .l()
                .ok()?;
            let class_name = env
                .new_string("com.networkmonitor.android.NetworkMonitorLog")
                .ok()?;
            let class_obj = env
                .call_method(
                    &loader,
                    "loadClass",
                    "(Ljava/lang/String;)Ljava/lang/Class;",
                    &[JValue::Object(&class_name)],
                )
                .ok()?
                .l()
                .ok()?;
            let class = JClass::from(class_obj);
            let level_text = env.new_string(level).ok()?;
            let message_text = env.new_string(&text).ok()?;
            env.call_static_method(
                &class,
                "write",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&level_text), JValue::Object(&message_text)],
            )
            .ok()?;
            Some(())
        })();
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        created
    });
    eprintln!("[{level}] {text}");
}
