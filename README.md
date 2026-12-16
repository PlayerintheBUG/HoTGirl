# HoTGirl

Head tracker da smartphone per Linux/Wayland: uno smartphone fissato alla testa
fornisce l'orientamento (IMU a 100 Hz), la webcam del PC fungerà da riferimento
lento per posizione e yaw. Lo stesso nucleo software alimenta due uscite:

- **Giochi e simulatori:** pacchetti UDP verso [opentrack](https://github.com/opentrack/opentrack).
- **Desktop:** puntatore assoluto sul monitor (portal RemoteDesktop / libei su KDE Plasma).

Il cursore dipende solo dalla direzione del naso; lo sguardo degli occhi non conta.
Solo software, nessun hardware aggiuntivo.

- Progettazione completa: [docs/PLAN.md](docs/PLAN.md)
- Come funziona il sistema, con diagrammi: [docs/HOW_IT_WORKS.md](docs/HOW_IT_WORKS.md)
- Formato dei pacchetti UDP: [docs/PROTOCOL.md](docs/PROTOCOL.md)

## Struttura

```
pc/                     Nucleo PC in Rust (workspace Cargo)
  hotgirl-protocol/     Formato dei pacchetti UDP telefono→PC e verso opentrack
  hotgirl-core/         Buffer campioni, sincronizzazione orologi, estrazione posa
  hotgirl-app/          Ricevitore UDP + finestra egui + invio opentrack
  spike-cursor/         Spike: cursore assoluto su Wayland (portal RemoteDesktop + libei)
android/                App Kotlin (foreground service, IMU fino a ~240 Hz via UDP)
```

## Stato

### Implementato

- **Protocollo telefono→PC** (`hotgirl-protocol`): header 16 B (magic, versione, seq,
  timestamp), sample 44 B (timestamp sensore + quaternione + accuracy), ping/pong per
  la sincronizzazione orologi. Test di roundtrip.
- **Pacchetto opentrack**: 6 double little-endian (x, y, z, yaw, pitch, roll), porta 4242.
- **Nucleo** (`hotgirl-core`): stima offset orologi stile NTP (solo pong a RTT minimo),
  buffer campioni ordinato nel tempo che scarta i pacchetti arrivati in ritardo (pronto
  per l'allineamento webcam), conversione dal mondo Android (Z in alto) alla
  convenzione opentrack (Y in alto) relativa a un centro, con asse di montaggio
  configurabile. Test unitari.
- **App PC** (`hotgirl-app`): ricevitore UDP su porta 5555 abbinato al primo telefono
  (per IP, «Dimentica telefono» per cambiarlo), finestra egui con posa live,
  «Ricentra» e scelta del montaggio, statistiche e offset orologi, invio a opentrack
  (un pacchetto per campione, fermo se il telefono tace), registrazione CSV opzionale.
- **Spike cursore** (`spike-cursor`): cursore assoluto via portal RemoteDesktop
  (`ConnectToEIS`) + libei, sweep dei 4 angoli di ogni monitor. Compila;
  **da validare su una sessione Plasma reale**.
- **App Android**: foreground service che invia `GAME_ROTATION_VECTOR` via UDP, alla frequenza scelta dal PC (50–200 Hz o il massimo del sensore, circa 240 Hz sul Pixel 9a)
  e risponde ai ping; wake lock + WifiLock a bassa latenza; UI minima con IP/porta.
  Compilata e provata sul Pixel 9a.

### Da implementare (in ordine di priorità)

1. Compilare/testare l'app Android su telefono reale e misurare frequenza, perdita
   pacchetti, offset orologi.
2. Validare lo spike cursore su Plasma 6.8 (via libei; in alternativa portal+ScreenCast).
3. Logging e misure v1 solo IMU: jitter, deriva a testa ferma, sincronizzazione.
4. Webcam: posa della testa (X/Y/Z) e correzione della deriva dello yaw.
5. Calibrazione guidata a 9 punti con feedback visivo (LM, parametri: mount, yaw, offset mira).
6. Geometria monitor: intersezione raggio-piano, conversione in pixel, isteresi.
7. Multi-monitor con calibrazione PnP e raffinamento globale.
8. Autenticazione UDP (token), restore token del portal, interruttore di modalità.
9. Rifinitura: recentra per i giochi, filtro 1€, profili, robustezza Android.

## Sviluppo (PC)

```sh
cd pc
cargo test --workspace
cargo run -p hotgirl-app                       # porta 5555
cargo run -p hotgirl-app -- 5555 misura.csv    # con registrazione
cargo run --bin analyze-log -- misura.csv      # statistiche della registrazione
cargo run --bin fake-phone -- 127.0.0.1:5555   # telefono simulato
cargo run -p spike-cursor   # richiede una sessione Wayland/KDE
```

### Uso rapido

1. Avvia `hotgirl-app` sul PC e l'app sul telefono con l'IP del PC.
2. In «Montaggio» scegli quale lato del telefono guarda in avanti (per esempio
   «Schermo in avanti» se lo schermo è rivolto in avanti sulla fronte).
3. Guarda dritto il monitor e premi «Ricentra». Ruotando la testa a sinistra lo yaw
   diventa positivo, alzando il naso il pitch diventa positivo; se opentrack li vuole
   al contrario, usa le sue opzioni di inversione.

## Calibrazione su un monitor (solo telefono)

Nell'app PC: sposta la finestra sul monitor da calibrare, imposta i pollici e premi
**Calibrazione a schermo intero**. Punta il naso su ognuno dei 9 bersagli (17 con
«griglia 4×4») e premi Spazio (il primo, al centro, fa anche da ricentra). Alla fine
compaiono:

- l'errore **su punti esclusi** (leave-one-out: ogni punto è previsto da un modello
  che non l'ha visto), in gradi, pixel e mm, per tre modelli:
  A (8 parametri, solo omografia), B (10, più la direzione del naso al ricentra) e
  C (11, monitor fisico e occhi che ruotano attorno al perno del collo). Viene usato
  quello con l'errore quadratico medio (RMS) più basso, segnato con `*`;
- un cerchio azzurro che segue il naso in tempo reale, passato nel filtro
  anti-tremolio 1€ (il punto grigio è il valore senza filtro). Il filtro si regola
  nella pagina «Opzioni».

Tasti: `T` test su bersagli casuali, `D` verifica deriva (ritorno al centro),
`S` registra l'adesivo, `A` riancora, `F` filtro sì/no, `R` rifai, `L` punto live,
`Esc` esci. Ogni misura finisce in `hotgirl-calib-<ora>.csv` nella cartella da cui
si lancia l'app; `cargo run -p hotgirl-app --bin refit-calib -- <file.csv> [pollici]`
ricalcola un registro con tutti i modelli e li misura sui punti di test.

**Riancoraggio.** Attacca un adesivo al centro della cornice superiore. Subito dopo
la calibrazione premi `S` e punta l'adesivo: la sua direzione diventa il riferimento.
Quando il punto azzurro si è spostato (deriva dello yaw, montaggio scivolato), premi
`A`, punta l'adesivo e premi Spazio: la correzione si applica senza rifare la
calibrazione. «Ricentra» nella finestra principale invece invalida la calibrazione.

## Mouse con la testa (KDE Plasma, Wayland)

L'app crea un mouse virtuale assoluto con uinput: su Plasma 6.8 il suo campo copre
l'intero desktop in pixel logici, quindi non serve nessun dialogo del portal. Serve
che l'utente sia nel gruppo `input` (per `/dev/uinput` e per leggere i tasti globali).
I monitor si leggono da `kscreen-doctor -o`.

1. Scegli **Monitor da calibrare**, sposta la finestra su quel monitor e calibra.
   Il primo monitor fa da ricentra; gli altri si calibrano nello stesso riferimento,
   senza ricentra. Una calibrazione riuscita viene usata subito dal mouse.
2. Registra l'adesivo (`S`) dopo la prima calibrazione.
3. **Ctrl+Alt+Spazio** o **Pausa** accende e spegne il mouse con la testa, da qualunque
   finestra. **Ctrl+Alt+A**: punta l'adesivo e resta fermo un secondo per riancorare.
4. Con «pausa quando usi il mouse» il mouse vero ha la precedenza: la testa riprende
   il controllo quando giri la testa di più di 4°. I clic si fanno col mouse vero.

Ricentra, il cambio di montaggio e «Dimentica telefono» cancellano le calibrazioni.

**Tasti rapidi** (pagina «Tasti rapidi», tutti modificabili, più combinazioni per
azione): attiva/disattiva il mouse (Ctrl+Alt+Spazio, Pausa), riancora (Ctrl+Alt+A),
registra l'adesivo (Ctrl+Alt+S), filtro sì/no (Ctrl+Alt+F), ricentra, clic sinistro,
clic destro e clic col cenno sì/no (questi quattro senza tasto predefinito). I tasti dei clic, tenuti premuti,
tengono premuto il pulsante e quindi trascinano; scegli un tasto che non usi, perché
arriva anche al programma in primo piano.

**Opzioni.**
- Filtro anti-tremolio: quattro preset (Reattivo, Equilibrato, Stabile, Molto stabile)
  o un unico cursore Reattivo ↔ Stabile; col mouse attivo mostra il tremolio del
  cursore in px senza e con filtro. Sotto «Avanzate» i due parametri del filtro 1€.
- Frequenza del sensore: Risparmio 50 Hz, Bilanciato 100 Hz, Fluido 200 Hz, Massimo
  (circa 240 Hz), oppure su misura; il PC la manda al telefono ogni secondo (pacchetto
  `SetRate`) e il telefono la applica e la ricorda. Più frequenza = più batteria.
- Sei temi grafici e lingua italiana o inglese.
- Impara dalle correzioni col mouse (spenta di base): quando ritocchi il cursore col
  mouse vero e poi clicchi, la distanza tra il clic e il punto della testa è l'errore
  in quel momento, e ogni clic ne corregge una parte (20% di base). Clic più lontani
  di 5° non contano. La posizione del cursore si chiede a KWin con uno script
  (`workspace.cursorPos`, Plasma 6) che risponde via D-Bus.
- Clic con un cenno della testa (spento di base, attivabile anche con un tasto
  rapido): muovi la testa di qualche grado in una direzione e torna in fretta. Il
  cursore continua a seguire la testa; se il cenno è valido torna al punto di
  partenza e clicca lì. Per ogni direzione (giù, su, sinistra, destra) scegli clic
  sinistro, destro, doppio o niente (di base: giù = sinistro, su = destro). Velocità
  minima, ampiezza minima e massima, tempo massimo, ritorno e tolleranza di traverso
  sono regolabili; ogni cenno è scritto nel terminale col motivo per cui ha cliccato o no.

**App del telefono.** Una schermata sola:
- stato del collegamento (Hz, ritardo di rete, mouse attivo) e un grande bottone
  Avvia/Ferma;
- PC salvati, rinominabili: «Cerca PC» li trova sulla rete (broadcast UDP
  `Discover`, il PC risponde `Announce` col suo nome), «Scansiona QR» legge il
  codice mostrato dall'app PC (Diagnostica, o Panoramica quando nessun telefono è
  collegato), «+» per un indirizzo a mano;
- anteprima 3D del telefono, per controllare che il supporto sia dritto;
- frequenza (stessi preset del PC, sincronizzata: vale l'ultima scelta) con il
  consumo della batteria misurato;
- scelta del sensore: giroscopio (predefinito), giroscopio + bussola, o la fusione
  AOSP ad alta frequenza, con vantaggi, problemi e consumo di ciascuno;
- vibrazione di conferma (attivabile) quando il PC riancora, registra l'adesivo o
  accende/spegne il mouse; lingua italiana o inglese.

Il telefono manda al PC batteria, temperatura, sensore e frequenza reale ogni
secondo (`PhoneStatus`): l'app PC li mostra in alto e avvisa sotto il 15% o
sopra i 40 °C. Le idee non ancora fatte sono in [docs/idee-future.md](docs/idee-future.md).

**Salvataggio.** Opzioni e tasti in `~/.config/hotgirl/config.json`; centro della testa,
calibrazioni dei monitor, adesivo e correzione in `~/.config/hotgirl/calibrazione.json`.
Al riavvio dell'app PC tutto torna valido finché l'app del telefono resta accesa; se
il telefono è stato riavviato, basta un riancoraggio sull'adesivo.

diventano errore (circa 1 cm sullo schermo per 1 cm di spostamento).

## Release

Le release le compila GitHub (`.github/workflows/release.yml`): nella pagina
Releases scegli «Draft a new release», crea un tag nuovo (per esempio
`v0.2.0-beta.2`, spuntando «Set as a pre-release» per le beta) e pubblica. In pochi
minuti alla release si aggiungono l'app PC per Linux x86_64 (`.tar.gz`), l'APK e
le impronte SHA256. Si può anche ricompilare una release esistente da Actions →
Release → «Run workflow», indicando il tag.
Senza chiave di firma l'APK è firmato con una chiave debug usa e getta, quindi per
aggiornarlo bisogna disinstallare la versione precedente; con i quattro secret
`HOTGIRL_KEYSTORE_BASE64`, `HOTGIRL_KEYSTORE_PASSWORD`, `HOTGIRL_KEY_ALIAS` e
`HOTGIRL_KEY_PASSWORD` viene firmato con la tua chiave e si aggiorna sopra la
precedente.
