const TRANSLATIONS: &[(&str, &str)] = &[
    ("Try UFLinux", "Vyzkoušet UFLinux"),
    ("Install UFLinux", "Nainstalovat UFLinux"),
    (
        "Explore the live desktop without installing UFLinux.",
        "Prozkoumejte živou plochu bez instalace UFLinuxu.",
    ),
    (
        "Choose how to install UFLinux on this computer.",
        "Zvolte, jak nainstalovat UFLinux na tento počítač.",
    ),
    ("Open Live Shell", "Otevřít živý shell"),
    (
        "Use the live system from the command line.",
        "Používejte živý systém z příkazového řádku.",
    ),
    (
        "EFI system partition (1 GiB)",
        "Systémový oddíl EFI (1 GiB)",
    ),
    (
        "BIOS boot partition (1 MiB) and boot filesystem (1 GiB)",
        "Spouštěcí oddíl BIOS (1 MiB) a souborový systém pro spouštění (1 GiB)",
    ),
    (
        "PReP partition (8 MiB) and boot filesystem (1 GiB)",
        "Oddíl PReP (8 MiB) a souborový systém pro spouštění (1 GiB)",
    ),
    ("remaining space", "zbývající místo"),
    ("Welcome", "Vítejte"),
    ("Install", "Instalovat"),
    ("Storage", "Úložiště"),
    ("Signed installation media", "Podepsané instalační médium"),
    ("Media and Alpine mirrors", "Médium a zrcadla Alpine"),
    (
        "Find a city or time zone",
        "Vyhledat město nebo časové pásmo",
    ),
    ("Root partition", "Kořenový oddíl"),
    ("Boot partition", "Spouštěcí oddíl"),
    ("Root filesystem", "Kořenový souborový systém"),
    ("Refresh drives", "Obnovit seznam disků"),
    ("Drive is read-only", "Disk je pouze pro čtení"),
    (
        "Drive contains mounted filesystems or live media",
        "Disk obsahuje připojené souborové systémy nebo živé médium",
    ),
    ("Drive is in use", "Disk se používá"),
    ("Unsupported drive", "Nepodporovaný disk"),
    (
        "Could not verify drive availability",
        "Dostupnost disku nelze ověřit",
    ),
    ("Select an available drive", "Vyberte dostupný disk"),
    (
        "Select a prepared root partition",
        "Vyberte připravený kořenový oddíl",
    ),
    (
        "Select separate compatible root and boot partitions on the selected disk",
        "Na vybraném disku zvolte samostatné kompatibilní oddíly pro systém a spouštění",
    ),
    (
        "Select a drive with room for an 8 GiB root and the boot partitions",
        "Vyberte disk s místem pro 8GiB kořenový oddíl a spouštěcí oddíly",
    ),
    ("Boot layout", "Rozložení spouštění"),
    ("Root and boot", "Kořenový a spouštěcí oddíl"),
    ("New partitions", "Nové oddíly"),
    ("Account", "Účet"),
    (
        "All data on the selected disk will be erased.",
        "Všechna data na vybraném disku budou smazána.",
    ),
    (
        "Boot files and bootloader sectors may be replaced.",
        "Spouštěcí soubory a sektory zavaděče mohou být nahrazeny.",
    ),
    ("Finishing installation", "Dokončování instalace"),
    ("No", "Ne"),
    ("Yes", "Ano"),
    ("Choose a valid time zone", "Vyberte platné časové pásmo"),
    ("Steps", "Kroky"),
    ("Welcome to UFLinux", "Vítejte v UFLinuxu"),
    (
        "Install UFLinux on this computer. Your choices are reviewed before anything is changed.",
        "Nainstalujte UFLinux do tohoto počítače. Před provedením změn své volby zkontrolujete.",
    ),
    ("Keyboard", "Klávesnice"),
    (
        "Choose the keyboard layout for the installed system. The live keyboard will not change.",
        "Vyberte rozložení klávesnice pro nainstalovaný systém. Klávesnice živého prostředí se nezmění.",
    ),
    ("Keyboard layout", "Rozložení klávesnice"),
    ("Installation source", "Zdroj instalace"),
    (
        "The signed installation media is used by default. Online packages require an existing connection.",
        "Ve výchozím nastavení se používá podepsané instalační médium. Online balíčky vyžadují existující připojení.",
    ),
    (
        "Allow official Alpine mirrors for packages missing from the media",
        "Povolit oficiální zrcadla Alpine pro balíčky chybějící na médiu",
    ),
    ("Storage", "Úložiště"),
    (
        "Choose a disk. Erasing removes all its data. Prepared partitions must be unmounted and on the selected disk.",
        "Vyberte disk. Smazání odstraní všechna jeho data. Připravené oddíly musí být odpojené a na vybraném disku.",
    ),
    ("Installation method", "Způsob instalace"),
    ("Disk", "Disk"),
    ("Prepared boot partition", "Připravený zaváděcí oddíl"),
    (
        "Prepared XFS root partition",
        "Připravený kořenový oddíl XFS",
    ),
    ("Looking for disks…", "Vyhledávají se disky…"),
    (
        "No available disks found.",
        "Nebyly nalezeny žádné dostupné disky.",
    ),
    ("Create your account", "Vytvořte svůj účet"),
    (
        "Choose the account you will use to sign in. The password must contain at least eight characters.",
        "Zvolte účet pro přihlášení. Heslo musí obsahovat alespoň osm znaků.",
    ),
    ("Your name", "Vaše jméno"),
    ("Username", "Uživatelské jméno"),
    ("Computer name", "Název počítače"),
    ("Password", "Heslo"),
    ("Repeat password", "Zopakujte heslo"),
    ("Time zone", "Časové pásmo"),
    (
        "Choose the time zone for the installed system.",
        "Zvolte časové pásmo nainstalovaného systému.",
    ),
    ("Review your choices", "Zkontrolujte své volby"),
    (
        "No changes have been made. Installation begins when you select Install.",
        "Zatím nebyly provedeny žádné změny. Instalace začne po stisknutí tlačítka Instalovat.",
    ),
    (
        "I understand the listed disk changes",
        "Rozumím uvedeným změnám na disku",
    ),
    ("Installing UFLinux", "Instaluje se UFLinux"),
    (
        "Keep your computer powered on until installation finishes.",
        "Do dokončení instalace ponechte počítač zapnutý.",
    ),
    ("Preparing…", "Příprava…"),
    ("Installation details", "Podrobnosti instalace"),
    ("Installation complete", "Instalace dokončena"),
    (
        "Restart to use your new UFLinux installation, or continue using the live session.",
        "Restartujte počítač pro použití nového systému UFLinux nebo pokračujte v živém prostředí.",
    ),
    (
        "› Review disk changes · ←→ Scroll",
        "› Kontrola změn disku · ←→ Posun",
    ),
    ("  Review disk changes", "  Kontrola změn disku"),
    ("Restart failed.", "Restart se nezdařil."),
    ("Restarting…", "Restartování…"),
    ("No matching time zones", "Žádné odpovídající časové pásmo"),
    ("↑↓ Scroll log", "↑↓ Posun protokolu"),
    (
        "↑↓ Move · Enter/Space Activate · PgUp/PgDn Log",
        "↑↓ Pohyb · Enter/Mezerník Aktivovat · PgUp/PgDn Protokol",
    ),
    (
        "Enter Finish editing · ↑↓ Move",
        "Enter Ukončit úpravy · ↑↓ Pohyb",
    ),
    (
        "↑↓ Move · ←→ Change · Enter/Space Activate",
        "↑↓ Pohyb · ←→ Změna · Enter/Mezerník Aktivovat",
    ),
    ("Restart now", "Restartovat"),
    ("Continue live session", "Pokračovat v živém prostředí"),
    ("Back", "Zpět"),
    ("Next", "Další"),
    ("Install", "Instalovat"),
    ("Select an available disk.", "Vyberte dostupný disk."),
    (
        "Select compatible boot and XFS root partitions.",
        "Vyberte kompatibilní zaváděcí a kořenový oddíl XFS.",
    ),
    (
        "Complete all fields and enter matching passwords of at least eight characters.",
        "Vyplňte všechna pole a zadejte shodná hesla o alespoň osmi znacích.",
    ),
    ("Select a time zone.", "Vyberte časové pásmo."),
    (
        "Check the name, username, computer name, and matching passwords (at least eight characters; no colon or line breaks).",
        "Zkontrolujte jméno, uživatelské jméno, název počítače a shodná hesla (alespoň osm znaků; bez dvojtečky a zalomení řádku).",
    ),
    (
        "Acknowledge the disk changes before installing.",
        "Před instalací potvrďte změny na disku.",
    ),
    (
        "Disk changed since review; review storage again",
        "Disk se od kontroly změnil; zkontrolujte úložiště znovu",
    ),
    (
        "Disk is mounted, in use, read-only, or is live media",
        "Disk je připojený, používá se, je pouze pro čtení nebo obsahuje živé médium",
    ),
    (
        "Signed installation media repository is unavailable",
        "Repozitář podepsaného instalačního média není dostupný",
    ),
    (
        "UEFI variables are unavailable",
        "Proměnné UEFI nejsou dostupné",
    ),
    (
        "Unsupported architecture or firmware mode",
        "Nepodporovaná architektura nebo režim firmwaru",
    ),
    (
        "Another UFLinux installation is already running",
        "Jiná instalace UFLinuxu již probíhá",
    ),
    (
        "Disk is too small for an 8 GiB XFS root",
        "Disk je příliš malý pro kořenový oddíl XFS o velikosti 8 GiB",
    ),
    (
        "Root filesystem must be at least 8 GiB",
        "Kořenový souborový systém musí mít alespoň 8 GiB",
    ),
    (
        "The EFI system partition must be FAT32",
        "Systémový oddíl EFI musí používat FAT32",
    ),
    (
        "PowerPC requires a PReP boot partition",
        "PowerPC vyžaduje zaváděcí oddíl PReP",
    ),
    (
        "Target root must be empty apart from boot and lost+found",
        "Kořenový oddíl musí být prázdný s výjimkou boot a lost+found",
    ),
    (
        "Target boot must be a normal directory",
        "Cílový adresář boot musí být běžný adresář",
    ),
    (
        "Installation failed. The target may be incomplete.",
        "Instalace selhala. Cílový systém může být neúplný.",
    ),
    ("Could not inspect disks.", "Disky nelze prozkoumat."),
    ("Preparing storage", "Připravuje se úložiště"),
    (
        "Installing system packages and bootloader",
        "Instalují se systémové balíčky a zavaděč",
    ),
    (
        "Applying personal settings",
        "Používají se osobní nastavení",
    ),
];
pub fn translate(text: &str, czech: bool) -> String {
    for (en, cs) in TRANSLATIONS {
        if text == *en || text == *cs {
            return if czech { *cs } else { *en }.to_string();
        }
    }
    text.to_string()
}
