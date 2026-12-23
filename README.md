# CRP-Optimizer

Aplicație nativă Windows 10/11 (scrisă în Rust) cu installer dedicat pentru optimizarea PC-ului și configurarea automată a clientului Minecraft (Java 25, Fabric 26.3, 20 de moduri verificate de performanță) pentru jucătorii **Cartier RP**.

Codul sursă este publicat în regim **Source-Available View-Only** pentru transparență completă, astfel încât orice jucător să poată verifica exact ce face aplicația, ce chei de registru sunt modificate și cum sunt păstrate backup-urile locale.

## Descărcare și Instalare (Windows 10/11 x64)

Descarcă installer-ul oficial direct din pagina de [Releases](https://github.com/VgamerV3/CRP-Optimizer/releases/latest):

- `CRP-Optimizer-Setup-windows-x64.exe` (installer nativ Windows x64, cu scurtături Start Menu & Desktop și dezinstalare curată din Windows Settings)
- `SHA256SUMS.txt` (pentru verificarea integrității fișierului descărcat)

### Verificare SHA-256 în PowerShell (opțional)

```powershell
Get-FileHash .\CRP-Optimizer-Setup-windows-x64.exe -Algorithm SHA256
```

Compară rezultatul cu suma din `SHA256SUMS.txt`.

### English Quick Install

Download `CRP-Optimizer-Setup-windows-x64.exe` and `SHA256SUMS.txt` from [Latest Release](https://github.com/VgamerV3/CRP-Optimizer/releases/latest), verify the SHA-256 hash if desired, run the installer, accept the AS-IS terms and license agreement, sign in with your Cartier RP website account, complete the mandatory 6-step first-run tour, and click **"Configurează tot automat (Recomandat)"** on `1. Acasă & Pași`.

## Acces, Termeni și Ghid Obligatoriu la Prima Utilizare

1. **Acceptare Termeni și Exonerare de Răspundere (AS IS):** atât installer-ul, cât și ecranul inițial al aplicației cer acceptarea explicită a termenilor de utilizare și a clauzei de exonerare de răspundere înainte de a folosi aplicația.
2. **Autentificare obligatorie cu contul Cartier RP:** optimizările și acțiunile de sistem sunt blocate până te conectezi printr-un singur click cu contul tău de pe `https://web.cartier-rp.com` (redirect local securizat pe `127.0.0.1` + opțiune de rezervă prin cod manual; parola nu este introdusă niciodată în aplicație). Token-ul de sesiune este protejat local cu Windows DPAPI.
3. **Prezentare ghidată obligatorie în 6 pași:** la prima autentificare, aplicația prezintă în 6 pași scurți și clari regulile de siguranță, diferențele de hardware, backup-urile automate, cum se folosesc optimizările Windows, Minecraft, Game Mode și Curățarea Sigură. Poți relua oricând prezentarea din `6. Cont & Setări`.

## Notă importantă privind rezultatele și răspunderea (AS IS)

Fiecare calculator sau laptop are o combinație diferită de componente (procesor, placă video, memorie RAM, drivere, versiune de Windows și aplicații de fundal). Din acest motiv, **optimizările nu pot garanta 100% rezolvarea tuturor problemelor de FPS, lag sau crash pe orice sistem**.

CRP-Optimizer este oferit strict **"ca atare" (AS IS)**, fără garanții, pe propria răspundere a utilizatorului. Orice modificare este salvată automat cu backup local în `%LOCALAPPDATA%\CRP-Optimizer\backups\state.json`, iar butonul **"Revenire totală la original"** dezactivează Game Mode și readuce toate setările Windows și Minecraft la starea inițială dintr-un singur click. Dezinstalarea aplicației nu șterge folderul de backup-uri al utilizatorului.

## Funcționalități principale

### 1. Configurare Automată Completă (1 Click) & Mod de Joc Rapid
- Pe ecranul principal `1. Acasă & Pași`, butonul **"Configurează tot automat (Recomandat)"** rulează automat, în fundal, cu bară de progres în 6 pași:
  1. Creează Punct de Restaurare Windows (dacă nu există deja).
  2. Aplică doar optimizările Windows sigure și recomandate pentru hardware-ul detectat.
  3. Instalează **Adoptium Temurin Java 25** (verificat SHA-256), activează accelerarea GPU High-Performance și pregătește profilele pentru launcher-ele detectate.
  4. Creează și înregistrează automat instanța/versiunea dedicată **`crpoptimizer`** (Fabric Loader 0.20.1 / MC 26.3) în toate launcher-ele compatibile detectate pe PC (Official Minecraft Launcher, TLauncher, SKLauncher, Modrinth App, Prism Launcher, MultiMC, ATLauncher, CurseForge și Mohist / Folder personalizat), instalează cele 20 de moduri de performanță verificate (inclusiv `crppackoptimizer 1.4.7`, `fastboot26 1.0.3` și `Raise Sound Limit Simplified`), profilul grafic potrivit hardware-ului (Ultra-Low 4 chunks pentru PC-uri <= 4.5 GB / iGPU slab sau 8-12 chunks pentru sisteme medii/performante) și configurările optimizate pentru Sodium, Sodium Extra, More Culling, ModernFix, CRP Pack Optimizer, Dynamic FPS, Lithium și ScalableLux.
  5. Rulează **Curățarea Sigură** pentru jurnale vechi, rapoarte de crash și cache-uri temporare.
  6. Verifică și actualizează automat driverul oficial al plăcii video (**NVIDIA**, **AMD** sau **Intel**, integrată sau dedicată) exclusiv de pe serverele oficiale ale producătorilor (inclusiv rezolvarea erorii Sodium `10.18.10.4252 -> 10.18.10.5161` pentru Intel HD 4000/2500 și Bay Trail). Dacă este necesară o actualizare, aplicația se închide scurt, instalează driverul printr-un helper separat fără OpenGL (pentru a preveni crash-ul la resetarea driverului video) și repornește automat cu rezumatul complet. Dacă nu există un driver oficial de gaming pentru o placă foarte veche, aplicația anunță clar utilizatorul să caute manual o versiune mai nouă.
- Cardul dedicat **Driver Placă Video (NVIDIA / AMD / Intel)** de pe `1. Acasă & Pași` permite verificarea și instalarea driverului oficial și separat, cu avertizare clară pentru versiunile Intel incompatibile cu Sodium.
- Direct sub hero se află butonul rapid **"Activează Game Mode" / "Dezactivează Game Mode"** pentru utilizare zilnică dintr-un singur click.

### 2. Peste 40 de optimizări Windows 10/11 reversibile (`2. Optimizări Windows`)
- **Memorie și Stocare:** paginare RAM adaptată sistemului, pagefile optimizat calculat automat după memoria RAM și spațiul liber pe C: pentru orice sistem (4 GB - 64+ GB RAM, cu minim 12 GB liberi pe C: și plafon de 25% din spațiul liber), dezactivare SysMain/Superfetch păstrând activă compresia de memorie Windows (`MMAgent`), NTFS `disablelastaccess`.
- **Grafică și Gaming:** Windows Game Mode, priorități MMCSS, dezactivare GameDVR și `GameBarPresenceWriter`, bypass DWM fullscreen (`DISABLEDXMAXIMIZEDWINDOWEDMODE HIGHDPIAWARE`) pentru `javaw.exe`, excluderi reversibile Windows Defender pentru `.minecraft` și Java 25, latență DXGI, MSI mode opțional (cu avertizare).
- **Rețea și Latență:** `TCPNoDelay` / `TcpAckFrequency=1` / `TcpDelAckTicks=0` pe interfețele IPv4 active, dezactivare Ethernet EEE / Wi-Fi PSM & MIMO SMPS strict unde driverul suportă, stivă TCP `netsh` (`autotuninglevel=normal`, `rss=enabled`, `rsc=disabled`, fără modificarea ECN), optimizare SMB, dezactivare Dynamic Interrupt Steering, buffere `*ReceiveBuffers` plafonate la maxim `1024` fără `*TransmitBuffers` bufferbloat.
- **Interfață, Confidențialitate, Servicii și NVIDIA:** dezactivare Windows Widgets / News & Interests și aplicații UWP în fundal, etichete clare de risc (`Sigur`, `Moderat`, `Atenție`), protecție automată pentru ecrane tactile și detectare automată NVIDIA.

### 3. Minecraft, Java 25, Fabric 26.3 și 20 de Moduri Verificate (`3. Minecraft & Moduri`)
- Interfață simplificată în 3 pași clari (fără butoane duplicate) + secțiune pliabilă **"Opțiuni avansate (opțional)"** închisă implicit:
  1. **Alege launcher-ul și instalează `'crpoptimizer'`**: un singur buton pregătește automat Java 25, accelerarea GPU High-Performance, profilul/instanța **`crpoptimizer`** (Fabric 0.20.1 / MC 26.3) în launcher-ul ales (inclusiv Modrinth App, Prism Launcher, MultiMC, ATLauncher, CurseForge, Official Minecraft Launcher, TLauncher și SKLauncher), cele 20 de moduri verificate criptografic (SHA-256 și SHA-512), nivelul grafic și rezoluția 3D salvată. `ImmediatelyFast`, `EntityCulling` și `Ixeris` sunt excluse permanent pentru stabilitate.
  2. **Rezoluție 3D (pentru FPS mai mare)**: slider interactiv (`50%`-`100%`), butoane rapide (`50%`, `65%`, `75%`, `85%`, `100%`, `Auto` cu țintă `30` / `45` / `60` FPS), previzualizare live pe captură reală din server (HUD 100% clar) și butonul **"Salvează și aplică rezoluția 3D"** care salvează atât în `settings.json`, cât și în `config/crppackoptimizer.json`.
  3. **Nivel grafic**: selector simplu cu 4 profile (4-12 chunks) care păstrează tastele, sensibilitatea și limba jucătorului și configurează automat Sodium, Sodium Extra, More Culling, ModernFix, CRP Pack Optimizer, Dynamic FPS, Lithium și ScalableLux.
- **Preferințe persistente (`settings.json`):** aplicația reține automat launcher-ul ales, folderul personalizat, rezoluția 3D, nivelul grafic, memoria RAM, motorul GC și opțiunea de verificare drivere GPU între sesiuni și la schimbarea launcher-ului.
- `CRP-Optimizer v1.0.20`: actualizare la `crppackoptimizer 1.4.9` (Streamer Mode dezactivează silențios Dynamic FPS în memorie fără mesajul „Dynamic FPS Disabled” de pe HUD).
- `CRP-Optimizer v1.0.19`: actualizare la `crppackoptimizer 1.4.8` (fix glife lipsă `□□□` la reload prin delegat non-closing pentru cache-ul Unihex și verificare stack FontSet, plus **Streamer Mode** în meniul ESC care dezactivează auto-pause și limitările FPS în fundal pentru vanilla și Dynamic FPS), `fastboot26 1.0.4` (recuperare automată la erori tranzitorii de încărcare Unihex) și păstrarea valorii `streamerMode` la reaplicarea preseturilor.
- `CRP-Optimizer v1.0.18`: preseturi sensibile la GPU/VRAM/laptop (4 GB mobile dGPU precum GTX 1650 / 1650 Ti / RTX 2050 / RTX 3050 4 GB selecteaza automat Echilibrat cu `entityDistanceScaling <= 1.0`, `leavesCullingMode = "CHECK"`, `improvedTransparency: false` si G1GC implicit pe laptopuri `<= 24 GB`), routing `GpuPreference=2` si excluderi Windows Defender pentru toate executabilele Java (Temurin/Adoptium, Modrinth `java_versions` si Official Launcher), plus `crppackoptimizer 1.4.7`.
- `CRP-Optimizer v1.0.17`: randare nativa DirectX 12 / Vulkan prin `wgpu` cu fallback automat la OpenGL (`glow`) pentru laptopuri Windows 10/11 cu GPU hibrid (AMD + NVIDIA / Intel + NVIDIA), plus optiune CLI `--renderer=dx12|vulkan|glow`, jurnal de pornire in `%LOCALAPPDATA%\CartierRP\Optimizer\startup.log` si eliminare blocaje la pornire (`OpenProcessToken` / `GetTokenInformation` in loc de `net session` si citire rapida CPU/RAM).
- `CRP-Optimizer v1.0.16`: detectare automată a mai multor dispozitive și modificări hardware (CPU / GPU / RAM) asociate aceluiași cont Cartier RP, afișarea numelui dispozitivului (Laptop/Desktop) și listarea dispozitivelor conectate în `6. Cont & Setări`, sincronizate cu comutatorul multi-dispozitiv din Panoul Owner.
- `CRP-Optimizer v1.0.9`: buton dedicat **"Actualizează modurile instanței"** care sincronizează instant modurile noi, actualizate și eliminate (urmărite prin `.crp-managed-mods.json`) păstrând intacte modurile adăugate manual de jucător.
- Detectare automată pentru 13 launcher-e: Official Minecraft Launcher, TLauncher, SKLauncher, Lunar Client, Badlion Client, FastClient, Feather Client, Prism Launcher, MultiMC, Modrinth App, ATLauncher, CurseForge și Mohist / Folder personalizat.
- Descarcă oficial **Adoptium Temurin Java 25** cu verificare SHA-256 și calculează automat RAM-ul optim (`1280 MB` pe <= 4.5 GB RAM, `1536 MB` pe 4.5-6 GB RAM fără `AlwaysPreTouch`, și `4-8 GB` pe 8-32 GB RAM) și motorul GC (G1GC cu `UseCompactObjectHeaders` / Generational ZGC).

### 4. Game Mode cu suport CPU hibrid (`4. Game Mode`)
- Detectează automat procesoarele hibride Intel (P-core / E-core) prin `GetSystemCpuSetInformation`.
- Alocă `javaw.exe` (Minecraft) cu prioritate ridicată și dezactivează EcoQoS pe **P-cores**, direcționează aplicațiile de fundal pe **E-cores**, blochează planul Intel iGPU la performanță maximă, curăță Standby List-ul și suspendă temporar `WSearch`.
- Restaurează automat planul de alimentare, `WSearch`, prioritatea și afinitatea CPU la dezactivare sau la închiderea aplicației.

### 5. Curățare Sigură (`5. Curățare Sigură`) și Actualizări Verificate (`6. Cont & Setări`)
- Curățarea analizează întâi fișierele temporare fără a șterge nimic și nu atinge niciodată `saves/`, conturile, `screenshots/`, `servers.dat`, `options.txt`, `config/`, `mods/` sau `resourcepacks/`.
- Actualizările din aplicație descarcă `CRP-Optimizer-Setup-windows-x64.exe` și `SHA256SUMS.txt` exclusiv prin HTTPS, verifică strict suma SHA-256 și lansează upgrade-ul automat al installer-ului.

## Cum poți verifica codul sursă (Open-Source Transparency)

- `src/auth.rs`: conectare browser prin loopback `127.0.0.1` + stocare token cu Windows DPAPI.
- `src/prefs.rs`: salvarea persistentă a preferințelor utilizatorului (`settings.json`).
- `src/backup.rs`: salvarea automată a valorilor originale și crearea Punctelor de Restaurare Windows.
- `src/system/drivers.rs`: detectarea plăcilor video (NVIDIA, AMD, Intel) și descărcarea/instalarea oficială HTTPS a driverelor.
- `src/tweaks/`: lista completă și exactă a celor 35+ optimizări reversibile.
- `src/minecraft/`: descărcare verificată Java 25, Fabric 26.3, 20 de moduri, preseturi echilibrate și curățare sigură.
- `src/updater.rs`: descărcare HTTPS + verificare strictă SHA-256 a installer-ului de actualizare.
- `installer/CRP-Optimizer.iss`: scriptul complet Inno Setup 6 pentru build-ul oficial din GitHub Actions.

## Licență

Distribuit sub licența **Cartier RP Source-Available View-Only** cu clauză AS-IS și limitare de răspundere (vezi [LICENSE](LICENSE)).

- Poți inspecta și audita codul sursă în scop de transparență și securitate.
- Copierea, modificarea, reutilizarea sau redistribuirea codului ori a executabilelor în alte proiecte sau servere sunt interzise fără acord scris prealabil.
