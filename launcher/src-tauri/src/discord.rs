//! ZvkVI: presença no Discord ("Jogando Grand Theft Auto VI") enquanto o jogo roda, como no Pinga
//! (mesmo aplicativo do Discord, `CLIENT_ID`).
//!
//! Fala com o Discord do PC pelo pipe local `\\.\pipe\discord-ipc-N` (o protocolo de IPC do
//! Discord: cabeçalho de 8 bytes, opcode e tamanho em little endian, e um JSON). O aplicativo
//! (`CLIENT_ID`) é o do usuário, com o nome e o ícone que aparecem no perfil. Sem Discord aberto,
//! tenta de novo a cada 15 s; quando o jogo fecha, o pipe é fechado e o Discord apaga a presença.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CLIENT_ID: &str = "1580016880624730217";

/// Se o jogo está rodando; e a sessão atual (uma nova partida encerra a thread da anterior).
static PLAYING: AtomicBool = AtomicBool::new(false);
static SESSION: AtomicU64 = AtomicU64::new(0);

/// O jogo começou: mostra a presença até [`stop`].
pub fn start() {
    let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    PLAYING.store(true, Ordering::SeqCst);
    let started = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = thread::Builder::new().name("discord".into()).spawn(move || run(session, started));
}

/// O jogo fechou.
pub fn stop() {
    PLAYING.store(false, Ordering::SeqCst);
}

fn current(session: u64) -> bool {
    PLAYING.load(Ordering::SeqCst) && SESSION.load(Ordering::SeqCst) == session
}

fn run(session: u64, started: u64) {
    while current(session) {
        if let Some(mut pipe) = connect() {
            if handshake(&mut pipe).is_ok() && set_activity(&mut pipe, started).is_ok() {
                // Fica com o pipe aberto: fechá-lo apaga a presença.
                while current(session) {
                    thread::sleep(Duration::from_millis(500));
                }
                return;
            }
        }
        for _ in 0..30 {
            if !current(session) {
                return;
            }
            thread::sleep(Duration::from_millis(500));
        }
    }
}

fn connect() -> Option<File> {
    (0..10).find_map(|n| {
        OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")).ok()
    })
}

fn frame(opcode: u32, body: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body.as_bytes());
    out
}

fn send(pipe: &mut File, opcode: u32, body: &str) -> std::io::Result<()> {
    pipe.write_all(&frame(opcode, body))?;
    // A resposta: cabeçalho e corpo (lidos e descartados).
    let mut head = [0u8; 8];
    pipe.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    let mut reply = vec![0u8; len.min(1 << 16)];
    pipe.read_exact(&mut reply)?;
    Ok(())
}

fn handshake(pipe: &mut File) -> std::io::Result<()> {
    send(pipe, 0, &format!(r#"{{"v":1,"client_id":"{CLIENT_ID}"}}"#))
}

fn activity_json(pid: u32, started: u64) -> String {
    format!(
        r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid},"activity":{{"details":"Playing Story Mode","timestamps":{{"start":{started}}}}}}},"nonce":"zvkvi-{started}"}}"#
    )
}

fn set_activity(pipe: &mut File, started: u64) -> std::io::Result<()> {
    send(pipe, 1, &activity_json(std::process::id(), started))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_the_opcode_the_length_and_the_body() {
        let f = frame(1, "{}");
        assert_eq!(f, [1, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
    }

    #[test]
    fn the_activity_is_valid_json() {
        let v: serde_json::Value = serde_json::from_str(&activity_json(42, 1700000000)).unwrap();
        assert_eq!(v["cmd"], "SET_ACTIVITY");
        assert_eq!(v["args"]["pid"], 42);
        assert_eq!(v["args"]["activity"]["timestamps"]["start"], 1700000000u64);
    }
}
