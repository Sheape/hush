//! Calls to the class `dev.hush.Phone`, whose methods take and give text.

use gpui_kit::{App, Task};
use jni::{
    Env, JavaVM,
    errors::Error,
    objects::{Global, JClass, JObject, JString, JValue},
    signature::RuntimeMethodSignature,
    strings::JNIString,
};
use std::{
    fmt::Write as _,
    path::Path,
    sync::{Arc, OnceLock},
};

static PHONE: OnceLock<(JavaVM, Global<JClass<'static>>)> = OnceLock::new();

/// Remember the class, which other threads could not look up by its name.
pub fn remember(env: &mut Env, class: &JClass) -> Result<(), Error> {
    let known = (env.get_java_vm()?, env.new_global_ref(class)?);
    let _ = PHONE.set(known);
    Ok(())
}

/// The failure is the exception's message, for the user to read.
pub fn call(method: &str, words: &[&str]) -> Result<Option<String>, String> {
    let (vm, class) = PHONE.get().ok_or("Android is not ready.")?;
    let mut signature = String::from("(");
    for _ in words {
        signature.push_str("Ljava/lang/String;");
    }
    let _ = write!(signature, ")Ljava/lang/String;");
    let answer = vm.attach_current_thread(|env| -> Result<Option<String>, Error> {
        let signature = RuntimeMethodSignature::from_str(&signature)?;
        let mut texts = Vec::with_capacity(words.len());
        for word in words {
            texts.push(env.new_string(word)?);
        }
        let texts: Vec<JValue> = texts.iter().map(|text| JValue::Object(text)).collect();
        let answer = env.call_static_method(
            class,
            JNIString::from(method),
            signature.method_signature(),
            &texts,
        )?;
        let answer: JObject = answer.l()?;
        if answer.is_null() {
            return Ok(None);
        }
        let answer = env.cast_local::<JString>(answer)?;
        Ok(Some(answer.try_to_string(env)?))
    });
    answer.map_err(|error| {
        tracing::warn!("Phone.{method}: {error}");
        format!("Android refused: {error}")
    })
}

/// The same, where nobody can do anything about a failure.
pub fn tell(method: &str, words: &[&str]) -> Option<String> {
    call(method, words).ok().flatten()
}

pub fn page_file(
    path: Arc<Path>,
    action: &'static str,
    cx: &mut App,
) -> Task<Result<bool, String>> {
    let (tx, rx) = futures_channel::oneshot::channel();
    let started = std::thread::Builder::new()
        .name("page-file".into())
        .spawn(move || {
            let answer = call("pageFile", &[&path.to_string_lossy(), action]);
            let _ = tx.send(answer);
        });
    cx.spawn(async move |_| {
        started.map_err(|e| e.to_string())?;
        match rx.await.map_err(|_| "The file operation stopped.")?? {
            None => Ok(false),
            Some(result) if result == "saved" => Ok(true),
            Some(why) => Err(why),
        }
    })
}
