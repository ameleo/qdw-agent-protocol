// SPDX-License-Identifier: MIT OR Apache-2.0

//! The D-Bus contract between a guest agent and its host.
//!
//! # Transport
//!
//! The host and the agent talk over a peer-to-peer D-Bus connection that runs
//! on the virtio-serial port [`PORT_NAME`]. On the host, the port is a
//! `-chardev dbus`, which QEMU exposes as `org.qemu.Display1.Chardev`:
//!
//! ```text
//! -device virtio-serial-pci,id=virtserial1
//! -chardev dbus,id=agent0,name=fr.ameleo.agent.0
//! -device virtserialport,name=fr.ameleo.agent.0,chardev=agent0,bus=virtserial1.0,nr=1
//! ```
//!
//! The host is the D-Bus client and starts the SASL handshake with
//! `AUTH ANONYMOUS`; the agent is the D-Bus server. Every new handshake on the
//! stream starts a new session, and the agent then drops all per-session
//! state, such as clipboard ownership and transfers in progress.
//!
//! # Objects
//!
//! * The agent exports [`AGENT_PATH`], with the core interface and one
//!   interface per channel.
//! * The host exports [`HOST_PATH`], with the interfaces the agent calls back,
//!   for example to fetch clipboard data.
//!
//! # Conventions
//!
//! * Text is UTF-8 with `\n` line endings on the wire. The agent converts it
//!   to the guest's conventions.
//! * Mouse buttons use the QEMU `InputButton` numbering; see [`Button`].
//! * Interfaces are versioned by name (`...1`). An incompatible change creates
//!   a new interface; an existing signature never changes.

/// The virtio-serial port name (`-device virtserialport,name=...`).
pub const PORT_NAME: &str = "fr.ameleo.agent.0";

/// The object path where the agent exports all its interfaces.
pub const AGENT_PATH: &str = "/fr/ameleo/Agent";

/// The object path where the host exports all its interfaces.
pub const HOST_PATH: &str = "/fr/ameleo/Host";

pub mod print_link;

pub mod iface {
    pub const AGENT: &str = "fr.ameleo.Agent1";
    pub const MOUSE: &str = "fr.ameleo.Agent.Mouse1";
    pub const CLIPBOARD: &str = "fr.ameleo.Agent.Clipboard1";
    pub const DISPLAY: &str = "fr.ameleo.Agent.Display1";
    pub const FILE_TRANSFER: &str = "fr.ameleo.Agent.FileTransfer1";
    pub const FILE_CLIPBOARD: &str = "fr.ameleo.Agent.FileClipboard1";
    pub const PRINTER: &str = "fr.ameleo.Agent.Printer1";
    pub const HOST_PRINTER: &str = "fr.ameleo.Host.Printer1";
    pub const HOST_CLIPBOARD: &str = "fr.ameleo.Host.Clipboard1";
    pub const HOST_FILE_CLIPBOARD: &str = "fr.ameleo.Host.FileClipboard1";
    pub const CONSENT: &str = "fr.ameleo.Agent.Consent1";
    pub const HOST_CONSENT: &str = "fr.ameleo.Host.Consent1";
}

/// Clipboard MIME types that the agent understands.
pub mod mime {
    pub const TEXT: &str = "text/plain;charset=utf-8";
    pub const PNG: &str = "image/png";
    pub const BMP: &str = "image/bmp";
    /// A file list in the MS-RDPECLIP format. The type name is the Windows
    /// and RDP clipboard format name. The data is a CLIPRDR_FILELIST
    /// (MS-RDPECLIP 2.2.5.2.3): a `cItems: u32` in little endian, followed by
    /// `cItems` FILEDESCRIPTORW structures of 592 bytes each. Names are
    /// relative and `\` separated, and each directory comes before its
    /// content. File data is read with `FileClipboard1.FileContents`.
    pub const FILE_LIST: &str = "FileGroupDescriptorW";
}

/// File clipboard constants (MS-RDPECLIP 2.2.5.3).
pub mod file_contents {
    /// `dwFlags`: return the file size, as 8 bytes in little endian.
    pub const SIZE: u32 = 0x1;
    /// `dwFlags`: return `requested` bytes starting at `position`.
    pub const RANGE: u32 = 0x2;
    /// The largest `requested` value honored in a single call.
    pub const MAX_RANGE: u32 = 4 * 1024 * 1024;
    /// The size of one FILEDESCRIPTORW structure.
    pub const DESCRIPTOR_SIZE: usize = 592;
}

/// The maximum payload of one `FileTransfer1.Write` call.
pub const FILE_CHUNK_MAX: usize = 256 * 1024;

/// Mouse buttons, numbered like the QEMU `InputButton` enumeration.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left = 0,
    Middle = 1,
    Right = 2,
    WheelUp = 3,
    WheelDown = 4,
    Side = 5,
    Extra = 6,
    WheelLeft = 7,
    WheelRight = 8,
}

impl TryFrom<u32> for Button {
    type Error = u32;
    fn try_from(v: u32) -> std::result::Result<Self, u32> {
        Ok(match v {
            0 => Self::Left,
            1 => Self::Middle,
            2 => Self::Right,
            3 => Self::WheelUp,
            4 => Self::WheelDown,
            5 => Self::Side,
            6 => Self::Extra,
            7 => Self::WheelLeft,
            8 => Self::WheelRight,
            other => return Err(other),
        })
    }
}

/// Errors returned by the agent.
#[derive(zbus::DBusError, Debug)]
#[zbus(prefix = "fr.ameleo.Agent.Error")]
pub enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    /// The user session is locked, so the request is refused.
    SessionLocked(String),
    /// There is not enough disk space. The message holds the number of free
    /// bytes.
    NotEnoughSpace(String),
    InvalidArgument(String),
    NotFound(String),
    /// The guest clipboard no longer holds the requested data.
    NoData(String),
    Failed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The core interface: the agent's identity and the channels it supports.
#[zbus::proxy(
    interface = "fr.ameleo.Agent1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait Agent {
    /// The agent version.
    #[zbus(property)]
    fn version(&self) -> zbus::Result<String>;

    /// The channel interfaces that this agent implements.
    #[zbus(property)]
    fn channels(&self) -> zbus::Result<Vec<String>>;

    /// True while the guest session is locked, or while the logon screen is
    /// shown.
    #[zbus(property)]
    fn session_locked(&self) -> zbus::Result<bool>;

    /// Tells the agent that the remote client went away. The agent drops
    /// clipboard ownership, aborts transfers, removes the client printers,
    /// and locks the guest session, but keeps the D-Bus session open. Call it when the remote client disconnects.
    fn reset(&self) -> zbus::Result<()>;
}

/// An absolute pointer that supports several heads.
///
/// Coordinates are relative to the head. `head` is the virtio-gpu scanout
/// index, which is also the index of the QEMU console for that head.
#[zbus::proxy(
    interface = "fr.ameleo.Agent.Mouse1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait Mouse {
    #[zbus(no_reply)]
    fn set_abs_position(&self, head: u32, x: u32, y: u32) -> zbus::Result<()>;

    #[zbus(no_reply)]
    fn press(&self, button: u32) -> zbus::Result<()>;

    #[zbus(no_reply)]
    fn release(&self, button: u32) -> zbus::Result<()>;

    /// Scrolls with high resolution, in Windows wheel units (120 is one
    /// notch).
    #[zbus(no_reply)]
    fn scroll(&self, dx: i32, dy: i32) -> zbus::Result<()>;
}

/// The clipboard, agent side.
///
/// The ownership model is the same as QEMU's `Display1.Clipboard`: whoever
/// copied last owns the clipboard and announces the MIME types it can
/// provide. The other side fetches the data on demand.
#[zbus::proxy(
    interface = "fr.ameleo.Agent.Clipboard1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait Clipboard {
    /// Tells the agent that the host now owns the clipboard. When a guest app
    /// pastes, the agent fetches the data with
    /// `fr.ameleo.Host.Clipboard1.Request`.
    fn grab(&self, serial: u32, mimes: Vec<String>) -> zbus::Result<()>;

    /// Tells the agent that the host gives up clipboard ownership.
    fn release(&self) -> zbus::Result<()>;

    /// Fetches the guest clipboard data in one of the announced types.
    fn request(&self, mimes: Vec<String>) -> zbus::Result<(String, Vec<u8>)>;

    /// The largest payload the host accepts, or -1 for no limit.
    #[zbus(property)]
    fn max_size(&self) -> zbus::Result<i32>;
    #[zbus(property)]
    fn set_max_size(&self, value: i32) -> zbus::Result<()>;

    /// Emitted when the guest clipboard changes.
    #[zbus(signal)]
    fn grabbed(&self, serial: u32, mimes: Vec<String>) -> zbus::Result<()>;

    /// Emitted when the guest clipboard is emptied or no longer holds
    /// anything the agent can export.
    #[zbus(signal)]
    fn released(&self) -> zbus::Result<()>;
}

/// The clipboard, host side. The agent calls it when a guest app pastes.
#[zbus::proxy(
    interface = "fr.ameleo.Host.Clipboard1",
    default_service = "fr.ameleo.Host",
    default_path = "/fr/ameleo/Host"
)]
pub trait HostClipboard {
    fn request(&self, serial: u32, mimes: Vec<String>) -> zbus::Result<(String, Vec<u8>)>;
}

/// File contents for a [`mime::FILE_LIST`] clipboard. The calls match the
/// MS-RDPECLIP File Contents Request and Lock/Unlock Clipboard Data PDUs.
///
/// Both sides implement the interface with the same signature: the agent as
/// `fr.ameleo.Agent.FileClipboard1`, for files copied in the guest, and the
/// host as `fr.ameleo.Host.FileClipboard1`, for files copied on the client
/// and pasted in the guest.
///
/// * `lindex` is the index of the file in the file list returned for the
///   grab.
/// * `flags` is [`file_contents::SIZE`] or [`file_contents::RANGE`].
/// * When `has_clip_data_id` is true, the request refers to the clipboard
///   content frozen by `LockClipData(clip_data_id)`; otherwise it refers to
///   the current content.
#[zbus::proxy(
    interface = "fr.ameleo.Agent.FileClipboard1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait FileClipboard {
    /// Freezes the current clipboard content under `clip_data_id`: its file
    /// contents stay readable after the clipboard changes, until the content
    /// is unlocked. This call may come before the file list is requested.
    fn lock_clip_data(&self, clip_data_id: u32) -> zbus::Result<()>;
    fn unlock_clip_data(&self, clip_data_id: u32) -> zbus::Result<()>;
    fn file_contents(
        &self,
        lindex: i32,
        flags: u32,
        position: u64,
        requested: u32,
        clip_data_id: u32,
        has_clip_data_id: bool,
    ) -> zbus::Result<Vec<u8>>;
}

/// The host side of [`FileClipboardProxy`]. The agent calls it when a guest app
/// pastes files that the host announced.
#[zbus::proxy(
    interface = "fr.ameleo.Host.FileClipboard1",
    default_service = "fr.ameleo.Host",
    default_path = "/fr/ameleo/Host"
)]
pub trait HostFileClipboard {
    fn lock_clip_data(&self, clip_data_id: u32) -> zbus::Result<()>;
    fn unlock_clip_data(&self, clip_data_id: u32) -> zbus::Result<()>;
    fn file_contents(
        &self,
        lindex: i32,
        flags: u32,
        position: u64,
        requested: u32,
        clip_data_id: u32,
        has_clip_data_id: bool,
    ) -> zbus::Result<Vec<u8>>;
}

/// Printer limits of the agent.
pub mod printer {
    /// The number of client printers that can be shown at the same time.
    pub const MAX_PRINTERS: u32 = 32;
    /// The largest PrintCapabilities or PrintTicket accepted by
    /// `AddPrinter`, in bytes.
    pub const MAX_XML: usize = 4 * 1024 * 1024;
    /// The largest job document chunk in one `WriteJob` call.
    pub const CHUNK_MAX: usize = 256 * 1024;
}

/// Client printers (RDP printer redirection with Easy Print), shown as
/// printers in the guest.
///
/// Jobs reach the host as OpenXPS documents, which the host writes to the
/// client's Easy Print printer.
///
/// The client driver's options are available in the guest: the agent builds
/// the printer's capabilities from the PrintCapabilities that the host gives
/// in `AddPrinter`, and the printing preferences open the client driver's
/// own dialog on the client ([`HostPrinterProxy::document_properties`]). The
/// settings the user chooses there stay with the guest printer and are sent
/// with every job.
///
/// Flow:
/// 1. The client announces a printer, and the host calls `AddPrinter`. The
///    call returns at once; the agent installs the printer for the logged on
///    user, either immediately or when the user logs on.
/// 2. When apps print, the agent calls `BeginJob`, `WriteJob`... and `EndJob`
///    on [`HostPrinterProxy`].
/// 3. When the client printer goes away, the host calls `RemovePrinter(id)`
///    and the agent deletes the printer at once. When the D-Bus session ends
///    (or on `Agent1.Reset`), the agent keeps the printers for 60 s, unusable.
///    A printer with the same name in the next session reuses its guest
///    printer, along with the user's settings; the others are then deleted.
///
/// The host chooses the printer ids.
#[zbus::proxy(
    interface = "fr.ameleo.Agent.Printer1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait Printer {
    /// `name` is the name shown in the guest. When `is_default` is true, the
    /// printer is the client's default printer, and the agent makes it the
    /// guest user's default printer.
    ///
    /// `capabilities` is the client driver's PrintCapabilities XML (MS-RDPEXPS
    /// `GetPrintCapabilities`). `default_ticket` is the driver's default
    /// PrintTicket (the ticket of its default DEVMODE), which gives the guest
    /// printer its defaults: the capabilities do not say which option is the
    /// default, so without it the agent guesses (one-sided, portrait, and so
    /// on). Either may be empty; without capabilities, the guest printer only
    /// has generic options. Each is at most [`printer::MAX_XML`] bytes.
    fn add_printer(
        &self,
        id: u32,
        name: &str,
        is_default: bool,
        capabilities: &str,
        default_ticket: &str,
    ) -> zbus::Result<()>;

    fn remove_printer(&self, id: u32) -> zbus::Result<()>;

    /// Answers [`HostPrinterProxy::document_properties`] with the PrintTicket the
    /// user chose in the client driver's dialog, or with `cancelled` set.
    fn document_properties_done(
        &self,
        request_id: u32,
        print_ticket: &str,
        cancelled: bool,
    ) -> zbus::Result<()>;
}

/// The host side of [`PrinterProxy`]: the client printers.
///
/// The agent sends a job document with `BeginJob`, then `WriteJob` for each
/// chunk in order (at most [`printer::CHUNK_MAX`] bytes each), then `EndJob`
/// once the host has received everything. The replies provide flow control:
/// the agent sends the next chunk after the previous call returns.
/// `AbortJob` drops a job, for example when it is cancelled in the guest or
/// the connection is lost. The agent chooses the job ids, which are unique
/// for the agent's lifetime.
///
/// PrintTickets are Print Schema XML for the client driver. They hold the
/// standard settings (`psk:`) and the client driver's own settings in its
/// namespaces. Their prefixes may differ from the client's: only the
/// namespace URIs matter.
#[zbus::proxy(
    interface = "fr.ameleo.Host.Printer1",
    default_service = "fr.ameleo.Host",
    default_path = "/fr/ameleo/Host"
)]
pub trait HostPrinter {
    /// `document_format` is the job's MIME type, `application/oxps`: the host
    /// writes the document to the client's Easy Print printer unchanged.
    /// `job_name` and `user_name` are as the guest app and user gave them,
    /// and may be empty. `print_ticket` holds the settings to print with, for
    /// the client driver: the user's choices from the guest dialogs and the
    /// client driver's dialog, including the driver's `PageDevmodeSnapshot`
    /// (its whole DEVMODE in base64, in the driver's `oemdriverpt` namespace)
    /// when it has one. The document already carries the same ticket as its
    /// job PrintTicket (`Metadata/Job_PT.xml`); it is given here for
    /// information.
    fn begin_job(
        &self,
        printer_id: u32,
        job_id: u32,
        document_format: &str,
        job_name: &str,
        user_name: &str,
        print_ticket: &str,
    ) -> zbus::Result<()>;
    fn write_job(&self, job_id: u32, data: Vec<u8>) -> zbus::Result<()>;
    /// Ends a job once the whole document is written. Returns when the host
    /// has taken the document.
    fn end_job(&self, job_id: u32) -> zbus::Result<()>;
    fn abort_job(&self, job_id: u32) -> zbus::Result<()>;

    /// Shows the client driver's own document properties dialog on the
    /// client (MS-RDPEXPS `ASYNC_DOC_PROPS_REQ`). The dialog starts from
    /// `print_ticket`, the guest printer's current settings as in
    /// [`HostPrinterProxy::begin_job`]: the client driver's ticket that the user
    /// chose last, whose `PageDevmodeSnapshot` is the DEVMODE to start from.
    /// The call returns at once. When the user closes the dialog, however
    /// long it stays open, the host calls [`PrinterProxy::document_properties_done`]
    /// with `request_id` and the client driver's PrintTicket. The agent keeps
    /// that ticket and sends it with the next jobs.
    fn document_properties(
        &self,
        printer_id: u32,
        request_id: u32,
        print_ticket: &str,
    ) -> zbus::Result<()>;
}

/// Desktop settings for remote sessions.
///
/// There is deliberately no monitor configuration here: resolution and
/// layout belong to the display driver (EDID and hotplug), and the agent
/// never changes the display configuration itself.
#[zbus::proxy(
    interface = "fr.ameleo.Agent.Display1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait Display {
    /// The agent keeps these settings across reboots and applies them again
    /// at every logon.
    fn set_effects(
        &self,
        disable_wallpaper: bool,
        disable_font_smoothing: bool,
        disable_animation: bool,
    ) -> zbus::Result<()>;
}

/// Files pushed from the host to the guest, saved in the user's Downloads
/// folder.
///
/// The method replies provide flow control: the host sends the next chunk
/// once `Write` has returned.
#[zbus::proxy(
    interface = "fr.ameleo.Agent.FileTransfer1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait FileTransfer {
    /// Starts a transfer and returns its id.
    fn start(&self, name: &str, size: u64) -> zbus::Result<u32>;
    /// Writes the next chunk, at most [`FILE_CHUNK_MAX`] bytes.
    fn write(&self, id: u32, data: Vec<u8>) -> zbus::Result<()>;
    /// Checks the size, keeps the file and shows the folder to the user.
    /// Returns the final file name, which may carry a ` (n)` suffix.
    fn finish(&self, id: u32) -> zbus::Result<String>;
    /// Cancels the transfer and deletes the partial file.
    fn cancel(&self, id: u32) -> zbus::Result<()>;
}

/// What the host asks the user's consent for: [`ConsentProxy::ask`]'s `kind`.
pub mod consent {
    /// Someone else sees the guest's screens (and hears its sound), and nothing more.
    pub const VIEW: u32 = 1;
    /// Someone else's keyboard and pointer act in the guest, besides the user's own.
    pub const CONTROL: u32 = 2;
    /// How long the user has to answer: past it, the agent answers no.
    pub const TIMEOUT_SECS: u32 = 30;
    /// The longest `who` the host sends, in characters; the agent cuts a longer one.
    pub const WHO_MAX: usize = 128;
}

/// The consent of the user signed in to the guest's session, before someone
/// else watches it or takes control of it (shadowing, remote assistance).
///
/// Only the agent asks, on the user's own desktop: the host never decides
/// for the user, and the remote client is not where consent is given.
///
/// 1. The host calls `Ask(id, kind, who)`. `id` names the request; the host
///    chooses it, unique for the D-Bus session. `kind` is one of the
///    [`consent`] kinds; `who` names the person asking, as the host knows
///    them (at most [`consent::WHO_MAX`] characters, shown as plain text).
/// 2. The agent shows the request on the user's desktop and answers once,
///    with `fr.ameleo.Host.Consent1.Answered(id, granted)`. It answers false
///    at once when no user is signed in, the session is locked, or the
///    logon screen is shown; false to a request that comes while another is
///    shown; and false after [`consent::TIMEOUT_SECS`] without an answer.
///    The request says it comes from remote access, and its default is no:
///    no key typed before it appeared answers it.
/// 3. While a consent it granted lasts, the agent shows the user who sees
///    or controls their session, with a way to stop it. When the user stops
///    it, the agent calls `fr.ameleo.Host.Consent1.Stopped(id)`.
/// 4. The host calls `End(id)` when what `id` granted is over (the person
///    left, or the host ended it), or to withdraw a request not answered
///    yet. The agent then removes what it shows for `id`, and sends nothing
///    more for it.
///
/// The host asks `CONTROL` only for a person whose `VIEW` consent lasts.
///
/// A consent belongs to the user who gave it, in their session: when the
/// session locks, its user signs out, or another user's session takes the
/// screen, the agent calls `Stopped` for every consent it granted. A new
/// D-Bus session drops them all, on both sides, without a call. Stopping a
/// view consent stops the control consent granted to the same person too:
/// the host ends both.
///
/// The agent lists `fr.ameleo.Agent.Consent1` in `Agent1.Channels` when it
/// implements it; the host asks nothing of an agent that does not.
#[zbus::proxy(
    interface = "fr.ameleo.Agent.Consent1",
    default_service = "fr.ameleo.Agent",
    default_path = "/fr/ameleo/Agent"
)]
pub trait Consent {
    /// Asks the signed-in user whether `who` may do `kind`. Returns at once;
    /// the answer comes through `fr.ameleo.Host.Consent1.Answered`.
    fn ask(&self, id: u32, kind: u32, who: &str) -> zbus::Result<()>;
    /// What `id` granted is over, or its request is withdrawn.
    fn end(&self, id: u32) -> zbus::Result<()>;
}

/// The host side of [`ConsentProxy`]: the user's answers, and their stops.
#[zbus::proxy(
    interface = "fr.ameleo.Host.Consent1",
    default_service = "fr.ameleo.Host",
    default_path = "/fr/ameleo/Host"
)]
pub trait HostConsent {
    /// The answer to `Ask(id)`, sent once.
    fn answered(&self, id: u32, granted: bool) -> zbus::Result<()>;
    /// The user stopped what `id` granted, or it no longer holds (the
    /// session locked, or its user changed).
    fn stopped(&self, id: u32) -> zbus::Result<()>;
}
