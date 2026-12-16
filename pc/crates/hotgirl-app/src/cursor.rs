//! Where the real cursor is, asked to KWin.
//!
//! On Wayland no program can read the cursor position directly. KWin
//! scripts can (`workspace.cursorPos`, Plasma 6), so we load a one-line
//! script that sends the position back to us over the session D-Bus, the
//! same trick `kdotool` uses. It takes a few tens of milliseconds, which is
//! fine for one question per click.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::Duration;

use zbus::blocking::{connection, Connection};

const OBJECT_PATH: &str = "/app/hotgirl/Cursor";
const INTERFACE: &str = "app.hotgirl.Cursor";

struct CursorSink {
    tx: Mutex<Sender<[f64; 2]>>,
}

#[zbus::interface(name = "app.hotgirl.Cursor")]
impl CursorSink {
    /// Called by the KWin script. Strings, because a JavaScript number may
    /// reach D-Bus as an integer or as a double.
    fn pos(&self, x: String, y: String) {
        if let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>()) {
            let _ = self.tx.lock().unwrap().send([x, y]);
        }
    }
}

pub struct CursorQuery {
    conn: Connection,
    rx: Receiver<[f64; 2]>,
    script: PathBuf,
    count: u64,
}

impl CursorQuery {
    pub fn new() -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let conn = connection::Builder::session()
            .and_then(|b| b.serve_at(OBJECT_PATH, CursorSink { tx: Mutex::new(tx) }))
            .and_then(|b| b.build())
            .map_err(|e| format!("D-Bus: {e}"))?;
        let name = conn.unique_name().ok_or("D-Bus: nessun nome")?.to_string();
        let script = std::env::temp_dir().join(format!("hotgirl-cursor-{}.js", std::process::id()));
        std::fs::write(&script, script_text(&name)).map_err(|e| format!("{e}"))?;
        Ok(Self {
            conn,
            rx,
            script,
            count: 0,
        })
    }

    /// The cursor position in desktop logical pixels.
    pub fn query(&mut self, timeout: Duration) -> Result<[f64; 2], String> {
        while self.rx.try_recv().is_ok() {}
        self.count += 1;
        let plugin = format!("hotgirl-cursor-{}-{}", std::process::id(), self.count);
        let path = self.script.to_string_lossy().to_string();
        let kwin = |path: &str, iface: &str, method: &str, body: &dyn erased::Body| {
            body.call(&self.conn, path, iface, method)
        };
        let id: i32 = kwin(
            "/Scripting",
            "org.kde.kwin.Scripting",
            "loadScript",
            &(path, plugin.clone()),
        )?
        .body()
        .deserialize()
        .map_err(|e| format!("KWin: {e}"))?;
        let run = kwin(
            &format!("/Scripting/Script{id}"),
            "org.kde.kwin.Script",
            "run",
            &(),
        );
        let got = run.and_then(|_| {
            self.rx
                .recv_timeout(timeout)
                .map_err(|_| "KWin non ha risposto".to_string())
        });
        let _ = kwin(
            "/Scripting",
            "org.kde.kwin.Scripting",
            "unloadScript",
            &(plugin,),
        );
        got
    }
}

impl Drop for CursorQuery {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.script);
    }
}

fn script_text(service: &str) -> String {
    format!(
        "callDBus(\"{service}\", \"{OBJECT_PATH}\", \"{INTERFACE}\", \"Pos\", \
         String(workspace.cursorPos.x), String(workspace.cursorPos.y));\n"
    )
}

/// Lets `query` pass bodies of different types through one closure.
mod erased {
    use zbus::blocking::Connection;
    use zbus::message::Message;

    pub trait Body {
        fn call(
            &self,
            c: &Connection,
            path: &str,
            iface: &str,
            method: &str,
        ) -> Result<Message, String>;
    }

    impl<T: serde::Serialize + zbus::zvariant::DynamicType> Body for T {
        fn call(
            &self,
            c: &Connection,
            path: &str,
            iface: &str,
            method: &str,
        ) -> Result<Message, String> {
            c.call_method(Some("org.kde.KWin"), path, Some(iface), method, self)
                .map_err(|e| format!("KWin: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_calls_back_with_strings() {
        let s = script_text(":1.42");
        assert!(s.starts_with(
            "callDBus(\":1.42\", \"/app/hotgirl/Cursor\", \"app.hotgirl.Cursor\", \"Pos\""
        ));
        assert!(s.contains("String(workspace.cursorPos.x)"));
    }
}
