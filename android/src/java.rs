//! Calling the activity, in Java.

use android_activity::AndroidApp;
use jni::{JNIEnv, JavaVM, objects::{JObject, JString, JValue}};

/// Runs `run` with the activity. What goes wrong there, as `what`, is logged, and gives `None`.
/// Objects it makes are let go of again right after.
pub fn call<R>(app: &AndroidApp, what: &str, run: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
    let done = || -> jni::errors::Result<R> {
        // SAFETY: Android's own, alive as long as the app; the activity isn't deleted here.
        let (vm, activity) = unsafe { (JavaVM::from_raw(app.vm_as_ptr().cast())?, JObject::from_raw(app.activity_as_ptr().cast())) };
        let mut env = vm.attach_current_thread_permanently()?;
        let result = env.with_local_frame(16, |env| run(env, &activity));
        if env.exception_check()? {
            env.exception_describe()?;
            env.exception_clear()?;
        }
        result
    }();
    done.inspect_err(|error| log::error!("{what}: {error}")).ok()
}

pub(crate) fn copied(app: &AndroidApp) -> Option<String> {
    call(app, "copied", |env, activity| {
        let text = env.call_method(activity, "copied", "()Ljava/lang/String;", &[])?.l()?;
        if text.is_null() {
            return Ok(None);
        }
        let text = JString::from(text);
        Ok(Some(String::from(env.get_string(&text)?)))
    })?
}

pub(crate) fn copy(app: &AndroidApp, text: &str) {
    call(app, "copy", |env, activity| {
        let text = env.new_string(text)?;
        env.call_method(activity, "copy", "(Ljava/lang/String;)V", &[JValue::Object(&text)])?;
        Ok(())
    });
}
