# Protocollo UDP telefono ↔ PC

Riferimento unico per l'app Android (`HeadTrackerService.kt`) e il crate Rust
`hotgirl-protocol`. Tutti gli interi e i float sono **little-endian**.
Se cambi qualcosa qui, aggiorna entrambi i lati e il test `sample_golden_bytes`.

## Header (16 byte, comune a tutti i pacchetti)

| Offset | Tipo | Campo | Note |
|---|---|---|---|
| 0 | u32 | magic | `0x48544752` ("HTGR") |
| 4 | u8 | versione | `1` |
| 5 | u8 | tipo | 1 = sample, 2 = ping, 3 = pong |
| 6 | u16 | seq | contatore che si azzera a 65535, per misurare le perdite |
| 8 | i64 | sent_ts | ora di invio del mittente (telefono: `elapsedRealtimeNanos`; PC: orologio monotono del PC) |

## Sample (telefono → PC, 44 byte in totale)

| Offset | Tipo | Campo |
|---|---|---|
| 16 | i64 | event_ts: istante del sensore, base `elapsedRealtimeNanos` |
| 24 | f32 ×4 | quaternione x, y, z, w di `GAME_ROTATION_VECTOR` (mondo Android: Z verso l'alto) |
| 40 | f32 | `SensorEvent.accuracy` (0–3), negativo se ignoto |

## Ping (PC → telefono, 24 byte) e Pong (telefono → PC, 32 byte)

| Offset | Tipo | Ping | Pong |
|---|---|---|---|
| 16 | i64 | t_pc: ora del PC all'invio | t_pc copiato dal ping |
| 24 | i64 | — | t_phone: `elapsedRealtimeNanos` alla risposta |

## Vettore di prova

Sample con seq `0x0102`, sent_ts `0x0A0B0C0D0E0F1011`, event_ts
`0x1122334455667788`, quaternione `(0, 0.5, -1, 1)`, accuracy `3`:

```
52 47 54 48 01 01 02 01  11 10 0F 0E 0D 0C 0B 0A
88 77 66 55 44 33 22 11  00 00 00 00 00 00 00 3F
00 00 80 BF 00 00 80 3F  00 00 40 40
```

## Uscita opentrack

48 byte: sei `f64` (x, y, z in metri; yaw, pitch, roll in gradi), porta 4242.
HoTGirl invia un pacchetto per ogni nuovo campione e smette se il telefono tace
da più di 250 ms.
