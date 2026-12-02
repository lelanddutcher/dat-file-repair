//! Calls to Rust commands that stream progress through a Tauri `Channel` and then return a
//! result (the card scan, imaging and rescue). The shell's bridge (`job_shell::tauri`) covers
//! plain calls and the job's event stream; this adds the one shape the card screen needs.

use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    async fn tauri_invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;

    /// `window.__TAURI__.core.Channel`.
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = Channel)]
    type Chan;

    #[wasm_bindgen(constructor, js_namespace = ["window", "__TAURI__", "core"], js_class = Channel)]
    fn new() -> Chan;

    #[wasm_bindgen(method, setter = onmessage)]
    fn set_onmessage(this: &Chan, f: &js_sys::Function);
}

/// An error from a command, as the back-end's `AppError` sends it.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppErr {
    pub kind: String,
    pub title: String,
    pub message: String,
    pub next_step: String,
}

impl AppErr {
    fn from_js(e: JsValue) -> AppErr {
        if let Ok(a) = serde_wasm_bindgen::from_value::<AppErr>(e.clone())
            && !a.title.is_empty()
        {
            return a;
        }
        AppErr {
            kind: "internal".into(),
            title: "Something went wrong".into(),
            message: e
                .as_string()
                .or_else(|| js_sys::JSON::stringify(&e).ok().map(String::from))
                .unwrap_or_default(),
            next_step: String::new(),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.kind == "cancelled"
    }
}

fn to_js<T: Serialize>(v: &T) -> JsValue {
    v.serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .unwrap_or(JsValue::UNDEFINED)
}

/// Calls `cmd` with `args` plus a channel under the name `progress`; each message goes to
/// `on_progress`. Returns the command's result.
pub async fn invoke_streaming<A, R, P>(
    cmd: &str,
    args: &A,
    on_progress: impl Fn(P) + 'static,
) -> Result<R, AppErr>
where
    A: Serialize,
    R: DeserializeOwned,
    P: DeserializeOwned + 'static,
{
    let ch = Chan::new();
    let cb = Closure::<dyn Fn(JsValue)>::new(move |v: JsValue| {
        if let Ok(p) = serde_wasm_bindgen::from_value::<P>(v) {
            on_progress(p);
        }
    });
    ch.set_onmessage(cb.as_ref().unchecked_ref());
    // A late message may still arrive after the result; the closure must outlive the call.
    cb.forget();
    let js = to_js(args);
    let _ = js_sys::Reflect::set(&js, &"progress".into(), &ch);
    let v = tauri_invoke(cmd, js).await.map_err(AppErr::from_js)?;
    serde_wasm_bindgen::from_value(v).map_err(|e| AppErr {
        kind: "internal".into(),
        title: "Unexpected answer".into(),
        message: e.to_string(),
        next_step: String::new(),
    })
}

/// A plain call whose error is an `AppError`.
pub async fn invoke<A: Serialize, R: DeserializeOwned>(cmd: &str, args: &A) -> Result<R, AppErr> {
    let v = tauri_invoke(cmd, to_js(args))
        .await
        .map_err(AppErr::from_js)?;
    serde_wasm_bindgen::from_value(v).map_err(|e| AppErr {
        kind: "internal".into(),
        title: "Unexpected answer".into(),
        message: e.to_string(),
        next_step: String::new(),
    })
}
