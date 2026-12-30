//! Pages of Windows Settings.

pub struct Page {
    /// what follows "ms-settings:"
    pub uri: &'static str,
    en: &'static str,
    de: &'static str,
    /// further words to find it by, separated by commas
    also: &'static str,
}

impl Page {
    pub fn title(&self, german: bool) -> &'static str {
        if german { self.de } else { self.en }
    }

    /// Every name with whether it is the one on show.
    pub fn names(&self, german: bool) -> Vec<(&'static str, bool)> {
        [(self.en, !german), (self.de, german)].into_iter().chain(self.also.split(',').filter(|a| !a.is_empty()).map(|a| (a, false))).collect()
    }
}

const fn page(uri: &'static str, en: &'static str, de: &'static str, also: &'static str) -> Page {
    Page { uri, en, de, also }
}

pub const PAGES: &[Page] = &[
    page("", "Settings", "Einstellungen", "system settings,windows settings,control panel,systemsteuerung"),
    page("display", "Display", "Bildschirm", "monitor,resolution,auflösung,brightness,helligkeit,scale,skalierung,hdr,refresh rate"),
    page("nightlight", "Night light", "Nachtmodus", "blue light,blaulicht"),
    page("sound", "Sound", "Sound", "audio,volume,lautstärke,speaker,lautsprecher,microphone,mikrofon,ton"),
    page("apps-volume", "Volume mixer", "Lautstärkemixer", "sound per app"),
    page("notifications", "Notifications", "Benachrichtigungen", "do not disturb,nicht stören"),
    page("quiethours", "Focus", "Fokus", "focus assist,konzentration"),
    page("powersleep", "Power & sleep", "Netzbetrieb und Energie", "energy,energie,screen timeout,standby,akku"),
    page("batterysaver", "Battery", "Akku", "energy saver,energiesparmodus,batterie"),
    page("storagesense", "Storage", "Speicher", "disk space,speicherplatz,cleanup,bereinigung,festplatte"),
    page("multitasking", "Multitasking", "Multitasking", "snap,alt tab,virtual desktops,virtuelle desktops"),
    page("clipboard", "Clipboard", "Zwischenablage", "copy paste,kopieren"),
    page("remotedesktop", "Remote Desktop", "Remotedesktop", "rdp"),
    page("about", "About this PC", "Info zu diesem PC", "system info,device name,gerätename,windows version,rename pc"),
    page("bluetooth", "Bluetooth & devices", "Bluetooth und Geräte", "pair,koppeln,headphones,kopfhörer"),
    page("printers", "Printers & scanners", "Drucker und Scanner", "print,drucken"),
    page("mousetouchpad", "Mouse", "Maus", "pointer speed,scroll,zeiger"),
    page("devices-touchpad", "Touchpad", "Touchpad", "gestures,gesten"),
    page("typing", "Typing", "Eingabe", "autocorrect,rechtschreibung"),
    page("network-status", "Network & internet", "Netzwerk und Internet", "ip address,ip-adresse"),
    page("network-wifi", "Wi-Fi", "WLAN", "wifi,wireless,drahtlos"),
    page("network-ethernet", "Ethernet", "Ethernet", "lan,cable,kabel"),
    page("network-vpn", "VPN", "VPN", ""),
    page("network-proxy", "Proxy", "Proxy", ""),
    page("network-mobilehotspot", "Mobile hotspot", "Mobiler Hotspot", "tethering"),
    page("network-airplanemode", "Airplane mode", "Flugzeugmodus", ""),
    page("personalization", "Personalisation", "Personalisierung", "personalization,theme"),
    page("personalization-background", "Background", "Hintergrund", "wallpaper,hintergrundbild,desktop background"),
    page("colors", "Colours", "Farben", "colors,dark mode,light mode,dunkelmodus,dunkler modus,accent,akzentfarbe"),
    page("themes", "Themes", "Designs", "desktop icons,desktopsymbole"),
    page("lockscreen", "Lock screen", "Sperrbildschirm", "screen saver,bildschirmschoner"),
    page("personalization-start", "Start menu", "Startmenü", ""),
    page("taskbar", "Taskbar", "Taskleiste", "tray icons"),
    page("fonts", "Fonts", "Schriftarten", "typeface"),
    page("appsfeatures", "Installed apps", "Installierte Apps", "uninstall,deinstallieren,programs,programme,remove app"),
    page("defaultapps", "Default apps", "Standard-Apps", "default browser,standardbrowser,file associations"),
    page("startupapps", "Startup apps", "Autostart", "autostart,startup programs,boot"),
    page("optionalfeatures", "Optional features", "Optionale Features", "windows features"),
    page("yourinfo", "Your info", "Ihre Infos", "account picture,kontobild"),
    page("emailandaccounts", "Email & accounts", "E-Mail und Konten", "mail"),
    page("signinoptions", "Sign-in options", "Anmeldeoptionen", "password,passwort,pin,fingerprint,fingerabdruck,windows hello,face"),
    page("otherusers", "Other users", "Andere Benutzer", "family,familie,add user"),
    page("dateandtime", "Date & time", "Datum und Uhrzeit", "clock,time zone,zeitzone,uhr"),
    page("regionlanguage", "Language & region", "Sprache und Region", "keyboard layout,tastaturlayout,tastatur"),
    page("speech", "Speech", "Spracherkennung", "voice"),
    page("gaming-gamebar", "Game Bar", "Game Bar", "xbox"),
    page("gaming-gamemode", "Game Mode", "Spielmodus", ""),
    page("easeofaccess", "Accessibility", "Barrierefreiheit", "ease of access,erleichterte bedienung"),
    page("easeofaccess-display", "Text size", "Textgröße", "bigger text,larger text,größerer text"),
    page("easeofaccess-magnifier", "Magnifier", "Bildschirmlupe", "zoom"),
    page("easeofaccess-narrator", "Narrator", "Sprachausgabe", "screen reader"),
    page("easeofaccess-keyboard", "Keyboard", "Tastatur", "sticky keys,einrastfunktion,on-screen keyboard"),
    page("privacy", "Privacy & security", "Datenschutz und Sicherheit", "permissions,berechtigungen"),
    page("privacy-location", "Location", "Standort", "gps"),
    page("privacy-webcam", "Camera access", "Kamerazugriff", "webcam,camera,kamera"),
    page("privacy-microphone", "Microphone access", "Mikrofonzugriff", ""),
    page("windowsdefender", "Windows Security", "Windows-Sicherheit", "defender,virus,antivirus,firewall"),
    page("windowsupdate", "Windows Update", "Windows Update", "updates,aktualisierung"),
    page("recovery", "Recovery", "Wiederherstellung", "reset pc,zurücksetzen"),
    page("activation", "Activation", "Aktivierung", "product key,licence,lizenz"),
    page("troubleshoot", "Troubleshoot", "Problembehandlung", "fix problems"),
    page("developers", "For developers", "Für Entwickler", "developer mode,entwicklermodus"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rank::best;

    #[test]
    fn pages_are_found_in_both_languages() {
        let first = |q: &str, german| best(PAGES, |p| p.names(german), q, 9).first().map(|(_, p)| p.uri);
        assert_eq!(first("wlan", true), Some("network-wifi"));
        assert_eq!(first("wifi", true), Some("network-wifi"));
        assert_eq!(first("dark mode", false), Some("colors"));
        assert_eq!(first("dunkel", false), Some("colors"));
        assert_eq!(first("einst", true), Some(""));
        assert_eq!(first("bluetooth", true), Some("bluetooth"));
        let mut uris: Vec<_> = PAGES.iter().map(|p| p.uri).collect();
        uris.sort();
        uris.dedup();
        assert_eq!(uris.len(), PAGES.len());
    }
}
