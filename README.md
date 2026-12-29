# PIRI

Schermo, mouse e tastiera dei tuoi PC Windows, attraverso la tua rete Tailscale.
Un solo `.exe`, nessun server, nessun account.

## Uso

1. Installa Tailscale su ogni PC, con lo stesso account.
2. Avvia `PIRI.exe` su tutti i PC e consentilo in Windows Firewall quando richiesto.
   Le versioni di PIRI devono essere uguali.
3. Scegli un PC dall'elenco. Ogni PC si apre in una finestra propria, anche più di uno insieme.

La barra in alto nella finestra (passa il mouse sulla lineetta) mostra il ritardo di andata e
ritorno, gli altri schermi, lo schermo intero e la disconnessione. Finché la finestra è attiva la
tastiera va all'altro PC, compresi Win e Alt+Tab; per uscire usa il mouse.

**Appunti.** Il testo copiato su un PC si incolla sull'altro. Restano fuori i testi oltre 1 MB e
quelli che i gestori di password marcano come riservati.

**File.** Trascina file o cartelle nella finestra, oppure usa *Invia file*: arrivano in Download.
Per il verso opposto copiali sull'altro PC (Ctrl+C) e premi *Prendi file copiati*. Un file con
lo stesso nome non viene mai sovrascritto.

## Sempre raggiungibile

Il pulsante *Attiva* nella finestra principale installa PIRI in `C:\Program Files\PIRI` con un
servizio che parte insieme a Windows. Così il PC si raggiunge anche prima dell'accesso, nella
schermata di blocco e con le finestre UAC. Serve un amministratore, una volta sola.

- In Tailscale attiva **Run unattended**, altrimenti prima dell'accesso la rete può mancare.
- *Disattiva* toglie il servizio; da Impostazioni > App si disinstalla tutto.
- Si aggiorna da solo (vedi sotto).

## Aggiornamenti

PIRI cerca una nuova release in questo repository all'avvio e poi ogni giorno. Dove è attivo
*Sempre raggiungibile* si aggiorna da solo quando nessuno sta controllando il PC, e se la nuova
versione non parte rimette la precedente. La versione portatile mostra il pulsante *Aggiorna*.

Le versioni compilate si trovano nel ramo `pronto`. Per pubblicarne una apri `Pubblica.exe` e
conferma: aggiunge la chiave di lettura, firma il programma e crea la release. La prima volta chiede:

- **token di sola lettura** (*fine-grained*, solo questo repository, *Contents: Read-only*): finisce
  dentro PIRI. Chi ha il file può estrarlo e leggere il codice, ma non modificarlo. Prima della
  scadenza va sostituito e va pubblicata una nuova versione, altrimenti i PC vanno aggiornati a mano;
- **token di pubblicazione** (come sopra, ma *Contents: Read and write*): non lascia quel PC;
- **file della firma**, la chiave privata Ed25519 che corrisponde a `src/firma.pub`. PIRI installa solo
  ciò che è firmato con questa chiave. Se si perde serve una nuova chiave e un'installazione a mano.

Tutto è cifrato per l'utente Windows in `%APPDATA%\PIRI\pubblica.dat`; per cambiare le chiavi basta
eliminare quel file. Un programma senza chiave di lettura non cerca aggiornamenti.

## Chi può collegarsi

Ogni dispositivo dello stesso account Tailscale, senza altre conferme. Sono esclusi gli altri
utenti, i dispositivi condivisi e quelli con tag. Per togliere l'accesso a un dispositivo,
rimuovilo dalla console di Tailscale.

- PIRI ascolta solo sull'indirizzo Tailscale (porta TCP 47110), mai sulla rete locale o su Internet.
- La cifratura è quella di Tailscale (WireGuard), da un capo all'altro.
- Durante una sessione il PC controllato mostra un avviso con il pulsante Interrompi. Se non può
  mostrarlo, la sessione non comincia. Sulla schermata di blocco e sulle finestre UAC, che stanno
  su un desktop separato, l'avviso non si vede.
- Solo chi sta controllando il PC può scambiare file, con i permessi di chi vi ha fatto l'accesso.
- Gli accessi sono annotati in `%APPDATA%\PIRI\accessi.log`, o in
  `C:\Program Files\PIRI\accessi.log` quando è attivo il servizio.

## Limiti attuali

- Ctrl+Alt+Canc non si può inviare.
- Senza il servizio non si controllano blocco, UAC e programmi avviati come amministratore.
- Il video è codificato dal processore; gli schermi oltre 3840x2160 arrivano a metà risoluzione.

## Compilazione (da Linux)

Servono Rust, `g++-mingw-w64-x86-64-win32` e `nasm`. Il percorso di MinGW in
`.cargo/config.toml` va adattato alla versione installata.

    rustup target add x86_64-pc-windows-gnu
    cargo test
    cargo build --release --target x86_64-pc-windows-gnu

La funzione `dev` serve solo alle prove senza Tailscale: non usarla per l'eseguibile vero.
