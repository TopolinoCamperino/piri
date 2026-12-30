# PIRI

Schermo, mouse e tastiera dei tuoi PC Windows, attraverso la tua rete Tailscale.
Un solo `.exe`, nessun server, nessun account. Si controllano anche da un telefono [Android](#android).

## Uso

1. Installa Tailscale su ogni PC, con lo stesso account.
2. Avvia `PIRI.exe` su tutti i PC e consentilo in Windows Firewall quando richiesto.
   Le versioni di PIRI devono essere uguali.
3. Scegli un PC dall'elenco. Ogni PC si apre in una finestra propria, anche più di uno insieme.

La barra in alto nella finestra (passa il mouse sulla lineetta) mostra il ritardo di andata e
ritorno, gli altri schermi, lo schermo intero e la disconnessione. Finché la finestra è attiva la
tastiera va all'altro PC, compresi Win e Alt+Tab; per uscire usa il mouse. L'altro PC usa la
stessa disposizione di tastiera di quello da cui scrivi, e alla fine torna alla sua.

**Appunti.** Testo, immagini e file copiati su un PC (Ctrl+C) si incollano sull'altro (Ctrl+V).
Per immagini e file aspetta l'avviso *Appunti pronti*. I file incollati passano da una cartella
temporanea, svuotata dopo un giorno. Restano fuori i testi oltre 1 MB, i file oltre 500 MB in
tutto e ciò che i gestori di password marcano come riservato. Taglia (Ctrl+X) copia soltanto.

**File.** Trascina file o cartelle nella finestra, oppure usa *Invia file*: arrivano in Download.
Per il verso opposto copiali sull'altro PC (Ctrl+C) e premi *Prendi file copiati*. Un file con
lo stesso nome non viene mai sovrascritto.

## Android

L'app controlla i PC dal telefono; il telefono non si può controllare. Serve Android 10 o successivo.

1. Installa Tailscale sul telefono, con lo stesso account dei PC, e attivalo.
2. Installa `PIRI.apk` dall'ultima release.
3. Aggiungi un PC con il suo nome o indirizzo Tailscale. Se ha PIRI 0.5 o successivo, gli altri PC
   compaiono da soli: un'app Android non può leggerli da Tailscale, quindi li chiede a quel PC.
   Con PIRI 0.4 l'app funziona lo stesso, ma ogni PC va aggiunto a mano.

| Gesto | Touchpad | Tocco diretto |
| --- | --- | --- |
| Tocco | clic | clic dove tocchi |
| Tieni premuto, o due dita | clic destro | clic destro |
| Tieni premuto e muovi | trascina | trascina |
| Un dito | muove il puntatore | scorre |
| Due dita | scorre | si sposta, se ingrandito |
| Pizzico | ingrandisce | ingrandisce |
| Tocco con tre dita | clic centrale | clic centrale |
| Tre dita in su o in giù | apre o chiude la tastiera | uguale |

I due pulsanti tondi aprono i comandi e la tastiera; si spostano insieme, trascinandoli. Sopra la
tastiera ci sono i tasti che il telefono non ha: Ctrl, Alt, Maiusc e Win valgono per il tasto
successivo, e con due tocchi restano premuti. Tastiere e mouse collegati al telefono funzionano come
su un PC.

- **File.** *Invia file*, oppure *Condividi* > PIRI da un'altra app. I file ricevuti vanno in Download.
- **Appunti.** Come tra PC, ma Android fa leggere ciò che copi solo quando PIRI è in primo piano.
  Con una rete a consumo immagini e file copiati sul PC si scaricano solo premendo *Prendi*.
- **Più PC.** Tornando all'elenco la sessione resta aperta, senza video. Dopo 10 minuti il PC si
  libera; rientrando ci si ricollega. Se cambia la rete il collegamento riparte da solo.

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

Le release si leggono senza chiavi, quindi solo quando il repository è pubblico. Se è privato PIRI
funziona normalmente e riprova ogni ora: gli aggiornamenti riprendono quando torna pubblico.

Pubblicare una versione: aumenta `version` in `Cargo.toml`, poi Actions > Pubblica > Run workflow.
Serve il segreto `PIRI_SIGNING_KEY` (Settings > Secrets and variables > Actions): la chiave privata
Ed25519 che corrisponde a `src/firma.pub`. PIRI installa solo ciò che è firmato con questa chiave.
Se si perde, servono una nuova chiave e un'installazione a mano.

L'app Android segnala le stesse release e si aggiorna con la conferma di Android. Per
pubblicare servono i segreti `PIRI_ANDROID_KEYSTORE` (un PKCS#12 in base64, chiave `piri`) e
`PIRI_ANDROID_PASSWORD`. Android accetta un aggiornamento solo se è firmato con la stessa chiave: se
si perde, l'app va disinstallata e installata da capo.

## Chi può collegarsi

Ogni dispositivo dello stesso account Tailscale, senza altre conferme. Sono esclusi gli altri
utenti, i dispositivi condivisi e quelli con tag. Per togliere l'accesso a un dispositivo,
rimuovilo dalla console di Tailscale.

- PIRI ascolta solo sull'indirizzo Tailscale (porta TCP 47110), mai sulla rete locale o su Internet.
- La cifratura è quella di Tailscale (WireGuard), da un capo all'altro.
- Sul PC controllato non compare nessun avviso: chi lo sta usando non sa che qualcuno è
  collegato e non può interrompere la sessione.
- Solo chi sta controllando il PC può scambiare file, con i permessi di chi vi ha fatto l'accesso.
- Gli accessi sono annotati in `%APPDATA%\PIRI\accessi.log`, o in
  `C:\Program Files\PIRI\accessi.log` quando è attivo il servizio.

## Limiti attuali

- Ctrl+Alt+Canc non si può inviare.
- Da Android, Alt+Tab e il tasto Win di una tastiera esterna restano al telefono: usa la barra dei tasti.
- Senza il servizio non si controllano blocco, UAC e programmi avviati come amministratore.
- Il video è codificato dal processore; gli schermi oltre 3840x2160 arrivano a metà risoluzione.

## Compilazione (da Linux)

Servono Rust, `g++-mingw-w64-x86-64-win32` e `nasm`. Il percorso di MinGW in
`.cargo/config.toml` va adattato alla versione installata.

    rustup target add x86_64-pc-windows-gnu
    cargo test
    cargo build --release --target x86_64-pc-windows-gnu

L'app Android richiede JDK 21 e l'SDK Android 36:

    cd android
    ./gradlew testDebugUnitTest assembleDebug

La versione di prova accetta anche indirizzi fuori da Tailscale: non usarla come app vera. Quella vera
si compila con `assembleRelease`, indicando chiave e password in `PIRI_ANDROID_KEYSTORE` (percorso del
file) e `PIRI_ANDROID_PASSWORD`.

La funzione `dev` serve solo alle prove senza Tailscale: non usarla per l'eseguibile vero.
