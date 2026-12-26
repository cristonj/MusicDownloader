//! Installs the app for the current Windows user, with no administrator.
//! Elsewhere it runs from wherever it was put.
#[cfg(windows)]
mod windows_user {
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Command,
    };

    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
            },
            UI::Shell::{IShellLinkW, ShellLink},
        },
        core::{HSTRING, Interface},
    };
    use windows_registry::CURRENT_USER;

    use crate::{
        tools,
        update::{PROGRAM, VERSION, beside, replace},
        util::{Error, Result},
    };

    const NAME: &str = "MusicDownloader";
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MusicDownloader";

    fn program() -> PathBuf {
        dirs::data_local_dir().unwrap_or_default().join("Programs").join(NAME).join("MusicDownloader.exe")
    }
    fn shortcuts() -> [Option<PathBuf>; 2] {
        let link = format!("{NAME}.lnk");
        [
            dirs::config_dir().map(|path| path.join(r"Microsoft\Windows\Start Menu\Programs").join(&link)),
            dirs::desktop_dir().map(|path| path.join(&link)),
        ]
    }
    pub fn installable() -> bool {
        !PROGRAM.to_string_lossy().eq_ignore_ascii_case(&program().to_string_lossy())
    }
    pub fn install(desktop: bool) -> Result<PathBuf> {
        let target = program();
        fs::create_dir_all(target.parent().unwrap_or(&target))?;
        let new = beside(&target, "download");
        fs::copy(&*PROGRAM, &new)?;
        // An older installed copy may be open right now.
        replace(&new, &target)?;
        let [start, on_desktop] = shortcuts();
        for path in start.into_iter().chain(on_desktop.filter(|_| desktop)) {
            shortcut(&target, &path).map_err(|_| Error::other("The shortcut could not be created."))?;
        }
        register(&target).map_err(|_| Error::other("The app could not be added to Windows' installed apps."))?;
        Ok(target)
    }
    /// After an update, Settings should show the version that is running.
    pub fn refresh() {
        if !installable() {
            let _ = register(&program());
        }
    }
    fn register(target: &Path) -> windows::core::Result<()> {
        let key = CURRENT_USER.create(UNINSTALL)?;
        let path = target.to_string_lossy();
        key.set_string("DisplayName", NAME)?;
        key.set_string("DisplayVersion", VERSION)?;
        key.set_string("Publisher", NAME)?;
        key.set_string("InstallLocation", target.parent().unwrap_or(target).to_string_lossy())?;
        key.set_string("UninstallString", format!("\"{path}\" --uninstall"))?;
        key.set_u32("NoModify", 1)?;
        key.set_u32("NoRepair", 1)
    }
    fn shortcut(target: &Path, link: &Path) -> windows::core::Result<()> {
        // SAFETY: plain COM calls on objects created and used on this thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            shell.SetPath(&HSTRING::from(target))?;
            shell.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
        }
    }
    pub fn uninstall() {
        let say = |text: &str| rfd::MessageDialog::new().set_title(NAME).set_description(text).show();
        let Some(instance) = crate::instance::hold() else {
            say("Close MusicDownloader first, then remove it again.");
            return;
        };
        let answer = rfd::MessageDialog::new()
            .set_title(NAME)
            .set_description(
                "Remove MusicDownloader, its settings, and its saved sign-ins?\n\nYour downloaded music stays.",
            )
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if answer != rfd::MessageDialogResult::Yes {
            return;
        }
        for path in shortcuts().into_iter().flatten() {
            let _ = fs::remove_file(path);
        }
        let _ = CURRENT_USER.remove_tree(UNINSTALL);
        drop(instance);
        tools::remove_all();
        if let (false, Some(folder)) = (installable(), program().parent()) {
            use std::os::windows::process::CommandExt;
            // A program can't delete itself; this waits for it to close first.
            // Without /s, the folder stays if anything else was put in it.
            let (program, folder) = (program().display().to_string(), folder.display());
            let _ = Command::new("cmd")
                .raw_arg(format!(
                    "/d /c ping -n 3 127.0.0.1 >nul & del /q \"{program}\" \"{program}.replaced\" & rmdir \"{folder}\""
                ))
                .creation_flags(0x0800_0000)
                .spawn();
        }
    }
}
#[cfg(windows)]
pub use windows_user::*;

#[cfg(not(windows))]
mod elsewhere {
    pub fn installable() -> bool {
        false
    }
    pub fn install(_desktop: bool) -> crate::util::Result<std::path::PathBuf> {
        Ok(crate::update::PROGRAM.clone())
    }
    pub fn refresh() {}
    pub fn uninstall() {}
}
#[cfg(not(windows))]
pub use elsewhere::*;
