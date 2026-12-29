# PIRI

Schermo, mouse e tastiera dei tuoi PC Windows, attraverso la tua rete Tailscale.
Un solo `.exe`, nessun server, nessun account.

## Uso

1. Installa Tailscale su ogni PC, con lo stesso account.
2. Avvia `PIRI.exe` su tutti i PC e consentilo in Windows Firewall quando richiesto.
3. Scegli un PC dall'elenco. Ogni PC si apre in una finestra propria, anche più di uno insieme.

La barra in alto nella finestra (passa il mouse sulla lineetta) mostra il ritardo di andata e
ritorno, gli altri schermi, lo schermo intero e la disconnessione. Finché la finestra è attiva la
tastiera va all'altro PC, compresi Win e Alt+Tab; per uscire usa il mouse.

## Chi può collegarsi

Ogni dispositivo dello stesso account Tailscale, senza altre conferme. Sono esclusi gli altri
utenti, i dispositivi condivisi e quelli con tag. Per togliere l'accesso a un dispositivo,
rimuovilo dalla console di Tailscale.

- PIRI ascolta solo sull'indirizzo Tailscale (porta TCP 47110), mai sulla rete locale o su Internet.
- La cifratura è quella di Tailscale (WireGuard), da un capo all'altro.
- Durante una sessione il PC controllato mostra sempre un avviso con il pulsante Interrompi.
- Gli accessi sono annotati in `%APPDATA%\PIRI\accessi.log`.

## Limiti attuali

- PIRI deve essere aperto sul PC da controllare: non parte ancora da solo dopo un riavvio.
- La schermata di blocco, le finestre UAC e i programmi avviati come amministratore non si controllano.
- Mancano trasferimento di file e appunti condivisi.
- Il video è codificato dal processore; gli schermi oltre 3840x2160 arrivano a metà risoluzione.

## Compilazione (da Linux)

Servono Rust, `g++-mingw-w64-x86-64-win32` e `nasm`. Il percorso di MinGW in
`.cargo/config.toml` va adattato alla versione installata.

    rustup target add x86_64-pc-windows-gnu
    cargo test
    cargo build --release --target x86_64-pc-windows-gnu

La funzione `dev` serve solo alle prove senza Tailscale: non usarla per l'eseguibile vero.
