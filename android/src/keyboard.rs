//! Between Android's keyboard, in Java, and the engine's text fields.

use android_activity::{AndroidApp, AndroidAppWaker};
use gpui::PlatformInputHandler;
use jni::{JNIEnv, objects::{JClass, JString, JValue}, sys::jint};
use std::{ops::Range, sync::Mutex};

/// A field's text and selection, counted as Java does (UTF-16).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    pub text: String,
    pub selected: Range<usize>,
}

/// The keyboard's latest, not yet given to the engine.
static TYPED: Mutex<Option<Field>> = Mutex::new(None);
static WAKER: Mutex<Option<AndroidAppWaker>> = Mutex::new(None);

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_waykit_android_WaykitActivity_typed(mut env: JNIEnv, _: JClass, text: JString, start: jint, end: jint) {
    let Ok(text) = env.get_string(&text) else { return };
    let (start, end) = (start.max(0) as usize, end.max(0) as usize);
    *TYPED.lock().unwrap() = Some(Field { text: text.into(), selected: start.min(end)..start.max(end) });
    if let Some(waker) = &*WAKER.lock().unwrap() {
        waker.wake();
    }
}

pub fn start(app: &AndroidApp) {
    *WAKER.lock().unwrap() = Some(app.create_waker());
}

pub fn typed() -> Option<Field> {
    TYPED.lock().unwrap().take()
}

/// Calls one of the activity's functions.
fn call(app: &AndroidApp, name: &str, field: Option<&Field>) {
    crate::java::call(app, name, |env, activity| {
        match field {
            Some(field) => {
                let text = env.new_string(&field.text)?;
                let (start, end) = (field.selected.start as jint, field.selected.end as jint);
                env.call_method(activity, name, "(Ljava/lang/String;II)V", &[JValue::Object(&text), start.into(), end.into()])?;
            }
            None => {
                env.call_method(activity, name, "()V", &[])?;
            }
        }
        Ok(())
    });
}

pub fn show(app: &AndroidApp, field: &Field) {
    call(app, "showKeyboard", Some(field));
}

pub fn hide(app: &AndroidApp) {
    call(app, "hideKeyboard", None);
}

pub fn changed(app: &AndroidApp, field: &Field) {
    call(app, "changed", Some(field));
}

/// What's in the engine's field.
pub fn read(handler: &mut PlatformInputHandler) -> Option<Field> {
    let selected = handler.selected_text_range(true)?.range;
    // Fields needn't say how long they are; asked for too much, they give what there is.
    let length = handler.text_length_utf16().unwrap_or(1 << 20);
    let mut actual = None;
    let text = handler.text_for_range(0..length, &mut actual).unwrap_or_default();
    Some(Field { text, selected })
}

/// Makes the engine's field say `new`, changing only the part that differs, so undo and what's
/// around it stay as they were.
pub fn write(handler: &mut PlatformInputHandler, old: &Field, new: &Field) {
    if let Some((range, text)) = difference(&old.text, &new.text) {
        handler.replace_text_in_range(Some(range), &text);
    }
    handler.set_selected_text_range(new.selected.clone());
}

/// The part of `old` (in UTF-16) that `new` has something else for, and that.
fn difference(old: &str, new: &str) -> Option<(Range<usize>, String)> {
    if old == new {
        return None;
    }
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let units = |chars: &[char]| chars.iter().map(|c| c.len_utf16()).sum::<usize>();
    let from = units(&a[..start]);
    Some((from..from + units(&a[start..a.len() - end]), b[start..b.len() - end].iter().collect()))
}
