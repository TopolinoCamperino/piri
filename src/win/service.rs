//! Accesso non presidiato: un servizio che parte con Windows e tiene vivo PIRI
//! nella sessione davanti allo schermo, anche prima del login.

use crate::{host::Current, journal::log, update};
use std::{
    fs, io,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Once,
        atomic::{AtomicBool, AtomicPtr, Ordering::SeqCst},
    },
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT},
        Security::*,
        Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW},
        System::{Com::*, JobObjects::*, Services::*, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
    },
    core::{Interface, PCWSTR, PWSTR, w},
};

/// La versione installata.
const INSTALLED: &str = "versione.txt";
/// Scritto dal nuovo processo quando è davvero in funzione.
const ALIVE: &str = "attivo.txt";
/// Una versione che non è partita e non va riprovata.
const REFUSED: &str = "rifiutata.txt";

const NAME: PCWSTR = w!("PIRI");
const UNINSTALL: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\PIRI";

windows::core::link!("kernel32.dll" "system" fn WTSGetActiveConsoleSessionId() -> u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Off = 0,
    On = 1,
    /// Attivo, ma con una versione diversa da questa.
    Outdated = 2,
}

static AGENT: AtomicBool = AtomicBool::new(false);

/// Vero nel processo avviato dal servizio, che gira con i permessi di sistema.
pub fn is_agent() -> bool {
    AGENT.load(SeqCst)
}

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into())).join("PIRI")
}

fn program() -> PathBuf {
    folder().join("PIRI.exe")
}

/// Il registro degli accessi del servizio: leggibile da tutti, modificabile solo dagli amministratori.
pub fn journal_folder() -> Option<PathBuf> {
    is_agent().then(folder)
}

struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: ottenuto da OpenSCManagerW, OpenServiceW o CreateServiceW.
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn manager(access: u32) -> windows::core::Result<Handle> {
    // SAFETY: nomi nulli indicano questo PC e il database predefinito.
    unsafe { OpenSCManagerW(None, None, access).map(Handle) }
}

fn open(access: u32) -> windows::core::Result<Handle> {
    let m = manager(SC_MANAGER_CONNECT)?;
    // SAFETY: `m` è valido per tutta la chiamata.
    unsafe { OpenServiceW(m.0, NAME, access).map(Handle) }
}

pub fn state() -> State {
    if open(SERVICE_QUERY_STATUS).is_err() {
        return State::Off;
    }
    // Il servizio si aggiorna da solo: una copia portatile più vecchia non deve sostituirlo.
    let installed = fs::read_to_string(folder().join(INSTALLED)).unwrap_or_default();
    let current = numbered(&installed);
    if current && !update::newer(update::VERSION, &installed) { State::On } else { State::Outdated }
}

fn numbered(version: &str) -> bool {
    update::newer(version, "0.0.0")
}

/// Rilancia questo programma come amministratore (Windows chiede conferma) e ne attende la fine.
pub fn elevated(argument: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let (exe, argument) = (wide(exe), wide(argument));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(argument.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: le stringhe vivono oltre la chiamata; il processo aperto viene chiuso.
    unsafe {
        if ShellExecuteExW(&mut info).is_err() || info.hProcess.is_invalid() {
            return false;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        code == 0
    }
}

/// Le modalità senza finestra principale. `None` se l'argomento non è uno di questi.
pub fn command(argument: &str) -> Option<i32> {
    let done = |r: io::Result<()>| match r {
        Ok(()) => 0,
        Err(e) => {
            log(&format!("{argument} non riuscito: {e}"));
            1
        }
    };
    Some(match argument {
        "--service" => done(dispatch()),
        "--install" => done(install().map(drop)),
        "--update" => done(replace_installed()),
        "--detach" => done(detach()),
        "--uninstall" => done(uninstall()),
        "--agent" => {
            AGENT.store(true, SeqCst);
            return None;
        }
        "--updated" => {
            forget_previous();
            return None;
        }
        _ => return None,
    })
}

// ---- Installazione -------------------------------------------------------------------------

fn tool(name: &str, args: &[&str]) -> io::Result<()> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let status = Command::new(Path::new(&root).join("System32").join(name))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW.0)
        .status()?;
    if status.success() { Ok(()) } else { Err(io::Error::other(format!("{name}: {status}"))) }
}

/// Restituisce la copia della versione precedente, se c'era.
fn install() -> io::Result<Option<PathBuf>> {
    let (mine, dest) = (std::env::current_exe()?, program());
    stop();
    fs::create_dir_all(folder())?;
    let mut previous = None;
    if mine != dest {
        remove_old();
        if dest.exists() {
            previous = Some(set_aside(&dest)?);
        }
        if let Err(e) = fs::copy(&mine, &dest) {
            if let Some(p) = &previous {
                let _ = fs::remove_file(&dest);
                fs::rename(p, &dest)?;
                let _ = start();
            }
            return Err(e);
        }
    }
    fs::write(folder().join(INSTALLED), update::VERSION)?;
    let line = wide(format!("\"{}\" --service", dest.display()));
    let service = register(PCWSTR(line.as_ptr()))?;

    let exe = format!("program={}", dest.display());
    let _ = tool("netsh.exe", &["advfirewall", "firewall", "delete", "rule", "name=PIRI"]);
    let port = format!("localport={}", crate::protocol::PORT);
    if let Err(e) = tool(
        "netsh.exe",
        &["advfirewall", "firewall", "add", "rule", "name=PIRI", "dir=in", "action=allow", "protocol=TCP", &port, &exe],
    ) {
        log(&format!("regola del firewall non creata: {e}"));
    }
    let quit = format!("\"{}\" --uninstall", dest.display());
    for (key, value) in [
        ("DisplayName", "PIRI"),
        ("DisplayVersion", env!("CARGO_PKG_VERSION")),
        ("DisplayIcon", &dest.display().to_string()),
        ("UninstallString", &quit),
    ] {
        let _ = tool("reg.exe", &["add", UNINSTALL, "/v", key, "/d", value, "/f"]);
    }
    if let Err(e) = shortcut(&dest) {
        log(&format!("collegamento non creato: {e}"));
    }
    drop(service);
    start()?;
    log(&format!("accesso sempre attivo: installato {}", update::VERSION));
    Ok(previous)
}

/// Un programma aperto non si può sovrascrivere, ma si può rinominare.
fn set_aside(dest: &Path) -> io::Result<PathBuf> {
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let old = folder().join(format!("PIRI.old{stamp}"));
    fs::rename(dest, &old)?;
    Ok(old)
}

fn start() -> io::Result<()> {
    let s = open(SERVICE_START)?;
    // SAFETY: servizio aperto con il permesso di avvio.
    unsafe { StartServiceW(s.0, None)? };
    Ok(())
}

// ---- Aggiornamenti -------------------------------------------------------------------------

/// Chiamato a ogni giro d'ascolto: la prima volta segnala che questa versione funziona.
pub fn healthy() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = fs::write(folder().join(ALIVE), update::VERSION);
    });
}

/// Nel servizio: controlla ogni giorno e aggiorna quando nessuno sta controllando il PC.
pub fn keep_updated(current: Current) {
    if !update::enabled() {
        return;
    }
    let minutes = |m: u64| sleep(Duration::from_secs(m * 60));
    if !cfg!(feature = "dev") {
        minutes(2);
    }
    let mut last_error = String::new();
    loop {
        match get_ready() {
            Ok(None) => minutes(24 * 60),
            Ok(Some((version, program))) => {
                while !current.reserve() {
                    minutes(1);
                }
                log(&format!("aggiornamento a {version}"));
                if let Err(e) = run_apart(&program) {
                    log(&format!("aggiornamento non avviato: {e}"));
                }
                // Di norma questo processo viene chiuso prima; altrimenti si riprova domani.
                minutes(5);
                current.release();
                minutes(24 * 60);
            }
            Err(e) => {
                if e != last_error {
                    log(&format!("controllo aggiornamenti: {e}"));
                    last_error = e;
                }
                minutes(60);
            }
        }
    }
}

fn get_ready() -> Result<Option<(String, PathBuf)>, String> {
    let Some(found) = update::check()? else { return Ok(None) };
    if fs::read_to_string(folder().join(REFUSED)).is_ok_and(|v| v == found.version) {
        return Ok(None);
    }
    let program = update::download(&found, |_| {})?;
    // Dentro Program Files: solo gli amministratori possono toccarlo dopo la verifica.
    let place = folder().join("aggiornamento");
    let file = place.join("PIRI.exe");
    fs::create_dir_all(&place).and_then(|_| fs::write(&file, program)).map_err(|e| e.to_string())?;
    Ok(Some((found.version, file)))
}

/// Fuori dal gruppo di processi del servizio, che sta per essere fermato.
fn run_apart(program: &Path) -> io::Result<()> {
    Command::new(program)
        .arg("--update")
        .creation_flags(CREATE_BREAKAWAY_FROM_JOB.0 | CREATE_NO_WINDOW.0)
        .spawn()
        .map(drop)
}

/// Eseguito dalla nuova versione. Se non entra in funzione, rimette la precedente.
fn replace_installed() -> io::Result<()> {
    AGENT.store(true, SeqCst); // stesso registro del servizio
    let _ = fs::remove_file(folder().join(ALIVE));
    let before = fs::read_to_string(folder().join(INSTALLED)).unwrap_or_default();
    let previous = install()?;
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(60) {
        if fs::read_to_string(folder().join(ALIVE)).is_ok_and(|v| v == update::VERSION) {
            log(&format!("aggiornato a {}", update::VERSION));
            return Ok(());
        }
        sleep(Duration::from_millis(500));
    }
    let Some(previous) = previous else { return Err(io::Error::other("la nuova versione non parte")) };
    log(&format!("la versione {} non parte: ripristino {before}", update::VERSION));
    stop();
    let _ = fs::write(folder().join(REFUSED), update::VERSION);
    set_aside(&program())?;
    fs::rename(previous, program())?;
    fs::write(folder().join(INSTALLED), before)?;
    start()
}

/// Versione portatile: prende il posto del proprio file, si riapre e termina.
pub fn replace_self(program: &[u8]) -> io::Result<()> {
    let mine = std::env::current_exe()?;
    let (new, old) = (mine.with_extension("nuovo"), mine.with_extension("vecchio"));
    fs::write(&new, program)?;
    let _ = fs::remove_file(&old);
    fs::rename(&mine, &old)?;
    if let Err(e) = fs::rename(&new, &mine).and_then(|_| Command::new(&mine).arg("--updated").spawn()) {
        let _ = fs::remove_file(&mine);
        fs::rename(&old, &mine)?;
        return Err(e);
    }
    std::process::exit(0);
}

/// Dopo la riapertura: elimina la versione precedente appena si libera.
fn forget_previous() {
    std::thread::spawn(|| {
        let Ok(old) = std::env::current_exe().map(|e| e.with_extension("vecchio")) else { return };
        for _ in 0..20 {
            if fs::remove_file(&old).is_ok() {
                return;
            }
            sleep(Duration::from_millis(500));
        }
    });
}

fn register(line: PCWSTR) -> io::Result<Handle> {
    let m = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    // SAFETY: tutte le stringhe e le strutture vivono per la durata delle chiamate.
    unsafe {
        let mut tries = 0;
        let service = loop {
            let made = CreateServiceW(
                m.0, NAME, NAME, SERVICE_ALL_ACCESS, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL, line, None, None, None, None, None,
            );
            match made.or_else(|e| OpenServiceW(m.0, NAME, SERVICE_ALL_ACCESS).map_err(|_| e)) {
                Ok(s) => break Handle(s),
                // Una rimozione precedente può richiedere qualche istante.
                Err(_) if tries < 20 => {
                    tries += 1;
                    sleep(Duration::from_millis(250));
                }
                Err(e) => return Err(e.into()),
            }
        };
        ChangeServiceConfigW(
            service.0, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, line, None,
            None, None, None, None, NAME,
        )?;
        let mut about = wide("Rende questo PC raggiungibile con PIRI dai dispositivi del proprio account Tailscale.");
        let about = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(about.as_mut_ptr()) };
        let _ = ChangeServiceConfig2W(service.0, SERVICE_CONFIG_DESCRIPTION, Some((&raw const about).cast()));
        let mut again = SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5000 };
        let failure = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86400,
            cActions: 1,
            lpsaActions: &mut again,
            ..Default::default()
        };
        let _ = ChangeServiceConfig2W(service.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some((&raw const failure).cast()));
        Ok(service)
    }
}

fn stop() {
    let Ok(s) = open(SERVICE_STOP | SERVICE_QUERY_STATUS) else { return };
    let mut status = SERVICE_STATUS::default();
    // SAFETY: servizio aperto con i permessi richiesti.
    unsafe {
        let _ = ControlService(s.0, SERVICE_CONTROL_STOP, &mut status);
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(10)
            && QueryServiceStatus(s.0, &mut status).is_ok()
            && status.dwCurrentState != SERVICE_STOPPED
        {
            sleep(Duration::from_millis(100));
        }
    }
}

fn detach() -> io::Result<()> {
    stop();
    if let Ok(s) = open(SERVICE_DELETE) {
        // SAFETY: servizio aperto con il permesso di eliminazione.
        unsafe { DeleteService(s.0)? };
    }
    log("accesso sempre attivo: disattivato");
    Ok(())
}

const SERVICE_DELETE: u32 = 0x0001_0000;

fn uninstall() -> io::Result<()> {
    detach()?;
    let _ = tool("netsh.exe", &["advfirewall", "firewall", "delete", "rule", "name=PIRI"]);
    let _ = tool("reg.exe", &["delete", UNINSTALL, "/f"]);
    if let Some(p) = shortcut_path() {
        let _ = fs::remove_file(p);
    }
    remove_old();
    for f in ["accessi.log", INSTALLED, ALIVE, REFUSED] {
        let _ = fs::remove_file(folder().join(f));
    }
    let _ = fs::remove_dir_all(folder().join("aggiornamento"));
    // Il programma in uso (questo) sparisce al prossimo riavvio, insieme alla cartella.
    for p in [program(), folder()] {
        if (if p.is_dir() { fs::remove_dir(&p) } else { fs::remove_file(&p) }).is_err() {
            let p = wide(p);
            // SAFETY: percorso terminato da zero; destinazione nulla significa eliminare.
            unsafe {
                let _ = MoveFileExW(PCWSTR(p.as_ptr()), None, MOVEFILE_DELAY_UNTIL_REBOOT);
            }
        }
    }
    Ok(())
}

fn remove_old() {
    for f in fs::read_dir(folder()).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().starts_with("PIRI.old") {
            let _ = fs::remove_file(f.path());
        }
    }
}

fn shortcut_path() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("ProgramData")?);
    Some(base.join(r"Microsoft\Windows\Start Menu\Programs\PIRI.lnk"))
}

fn shortcut(to: &Path) -> io::Result<()> {
    let path = shortcut_path().ok_or(io::ErrorKind::NotFound)?;
    let (to, path) = (wide(to), wide(path));
    // SAFETY: COM inizializzato su questo thread; stringhe valide per la durata delle chiamate.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(to.as_ptr()))?;
        link.cast::<IPersistFile>()?.Save(PCWSTR(path.as_ptr()), true)?;
    }
    Ok(())
}

// ---- Servizio ------------------------------------------------------------------------------

static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

fn dispatch() -> io::Result<()> {
    let mut name = wide("PIRI");
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: tabella terminata da una voce vuota e viva fino all'arresto del servizio.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr())? };
    Ok(())
}

fn report(state: SERVICE_STATUS_CURRENT_STATE) {
    let running = state == SERVICE_RUNNING;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if running { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWaitHint: if running { 0 } else { 5000 },
        ..Default::default()
    };
    // SAFETY: riferimento ottenuto da RegisterServiceCtrlHandlerExW.
    unsafe {
        let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(STATUS.load(SeqCst)), &status);
    }
}

unsafe extern "system" fn control(
    code: u32,
    _: u32,
    _: *mut core::ffi::c_void,
    _: *mut core::ffi::c_void,
) -> u32 {
    if matches!(code, SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN) {
        report(SERVICE_STOP_PENDING);
        STOP.store(true, SeqCst);
    }
    0
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    // SAFETY: registrazione prevista all'inizio di ServiceMain.
    let Ok(handle) = (unsafe { RegisterServiceCtrlHandlerExW(NAME, Some(control), None) }) else { return };
    STATUS.store(handle.0, SeqCst);
    // Il servizio scrive nello stesso registro del processo che avvia.
    AGENT.store(true, SeqCst);
    report(SERVICE_RUNNING);
    supervise();
    report(SERVICE_STOPPED);
}

struct Child {
    process: HANDLE,
    session: u32,
    /// Chiuderlo termina il processo, anche se il servizio cade.
    job: HANDLE,
}

impl Drop for Child {
    fn drop(&mut self) {
        // SAFETY: riferimenti creati in `launch`.
        unsafe {
            let _ = CloseHandle(self.job);
            WaitForSingleObject(self.process, 3000);
            let _ = CloseHandle(self.process);
        }
    }
}

fn supervise() {
    let mut child: Option<Child> = None;
    let mut next = Instant::now();
    while !STOP.load(SeqCst) {
        // SAFETY: nessun argomento.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        // SAFETY: processo aperto finché esiste `child`.
        let alive = child
            .as_ref()
            .is_some_and(|c| c.session == session && unsafe { WaitForSingleObject(c.process, 0) } == WAIT_TIMEOUT);
        if !alive {
            child = None;
            // u32::MAX: nessuna sessione davanti allo schermo, per esempio durante un cambio utente.
            if session != u32::MAX && Instant::now() >= next {
                next = Instant::now() + Duration::from_secs(2);
                match launch(session) {
                    Ok(c) => child = Some(c),
                    Err(e) => log(&format!("avvio nella sessione {session} non riuscito: {e}")),
                }
            }
        }
        sleep(Duration::from_millis(300));
    }
}

fn launch(session: u32) -> io::Result<Child> {
    let mut line = wide(format!("\"{}\" --agent", std::env::current_exe()?.display()));
    let mut place = wide(r"winsta0\default");
    // SAFETY: ogni riferimento aperto è chiuso o passa a `Child`; le strutture hanno la propria dimensione.
    unsafe {
        let job = CreateJobObjectW(None, None)?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        let (mut own, mut token) = (HANDLE::default(), HANDLE::default());
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)?;
        let copied =
            DuplicateTokenEx(own, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut token);
        let _ = CloseHandle(own);
        copied?;
        let start = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(place.as_mut_ptr()),
            ..Default::default()
        };
        let mut made = PROCESS_INFORMATION::default();
        let started = SetTokenInformation(token, TokenSessionId, (&raw const session).cast(), 4).and_then(|_| {
            CreateProcessAsUserW(
                Some(token), None, Some(PWSTR(line.as_mut_ptr())), None, None, false,
                CREATE_SUSPENDED | CREATE_NO_WINDOW, None, None, &start, &mut made,
            )
        });
        let _ = CloseHandle(token);
        if let Err(e) = started {
            let _ = CloseHandle(job);
            return Err(e.into());
        }
        // Sospeso finché non è legato al servizio, così non può sfuggirgli.
        let bound = AssignProcessToJobObject(job, made.hProcess);
        if bound.is_err() {
            let _ = TerminateProcess(made.hProcess, 1);
        }
        ResumeThread(made.hThread);
        let _ = CloseHandle(made.hThread);
        let child = Child { process: made.hProcess, session, job };
        bound?;
        Ok(child)
    }
}

