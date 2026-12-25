# CRP-Optimizer

Aplicatie nativa **Windows 10/11 (x64)** si **Linux (x64)** scrisa in Rust pentru optimizarea sigura si reversibila a sistemului si configurarea automata a clientului **Minecraft Java 26.3** (Java 25, Fabric Loader 0.20.1, 20 de moduri verificate) pentru jucatorii **Cartier RP**.

Codul sursa este publicat in regim **Source-Available View-Only** pentru transparenta completa, astfel incat orice jucator sa poata verifica exact ce fisiere si setari sunt atinse si cum sunt pastrate backup-urile locale cu sume SHA-256.

## Descarcare si Instalare

Descarca pachetul potrivit din [Releases](https://github.com/VgamerV3/CRP-Optimizer/releases/latest):

- **Windows 10/11 x64**: `CRP-Optimizer-Setup-windows-x64.exe`
- **Linux x64 (AppImage)**: `CRP-Optimizer-linux-x64.AppImage`
- **Linux x64 (Debian / Ubuntu / Mint)**: `CRP-Optimizer-linux-x64.deb`
- **Linux x64 (arhiva portabila)**: `CRP-Optimizer-linux-x64.tar.gz`
- **Android (MJ Launcher, PojavLauncher, ZalithLauncher)**: vezi [crp-optimizer-android](https://github.com/VgamerV3/crp-optimizer-android/releases/latest)
- **Verificare integritate**: `SHA256SUMS.txt`

### Windows (PowerShell)

```powershell
Get-FileHash .\CRP-Optimizer-Setup-windows-x64.exe -Algorithm SHA256
```

### Linux (AppImage)

```bash
chmod +x CRP-Optimizer-linux-x64.AppImage && ./CRP-Optimizer-linux-x64.AppImage
```

## Ce este nou in v2.0.2

- Fix crash `SIGSEGV` pe warm-cache prin dezactivarea cache-ului manual `GL41C.glProgramBinary` in `crpoptimizerengine` (`1.0.2+mc26.3`).
- Fix `SharedZipFileAccess` ref-counting si citire fallback in `crpoptimizerengine` (`1.0.2+mc26.3`) pentru incarcarea fiabila a pachetelor serverului multi-strat pe Minecraft 26.3.
- Dezactivare `__GL_THREADED_OPTIMIZATIONS=0` pe NVIDIA Linux pentru compatibilitate deplina cu Sodium si prevenirea crash-urilor din driver.

## Ce este nou in v2.0.1

- Inlocuire completa a vechiului `crppackoptimizer` si a numelui `crpengine` cu motorul clean-room **`crpoptimizerengine` (`1.0.2+mc26.3`)** din [VgamerV3/crpoptimizerengine](https://github.com/VgamerV3/crpoptimizerengine).
- Stergere automata a JAR-urilor vechi `crppackoptimizer-*.jar` si `crpengine-*.jar` la sincronizare (listate si in lista de moduri blocate pentru compatibilitate).
- Configuratie noua la `config/crpoptimizerengine.json`, cu migrare automata a optiunii `streamerMode` din vechile `config/crpengine.json` si `config/crppackoptimizer.json`.
- **Zero excluderi Windows Defender** in modurile automate (optiunea a fost eliminata complet pentru siguranta jucatorilor).
- **Rollback atomic verificat SHA-256** cu raport explicit al erorilor (nicio eroare de restaurare nu mai este ignorata).
- Suport nativ **Linux x64** (`AppImage`, `.deb`, `.tar.gz`), ascunzand setarile specifice Windows si detectand launcher-ele Linux.
- Profilare automata SSD/HDD si randare `wgpu` (DirectX 12 / Vulkan) cu fallback automat pe OpenGL (`glow`).

## Acces, Termeni si Siguranta

1. **Termeni AS-IS**: atat installer-ul, cat si primul ecran al aplicatiei cer acceptarea explicita a termenilor de utilizare inainte de a rula orice actiune.
2. **Conectare cu contul Cartier RP**: optimizarea se deblocheaza dupa conectare prin browser pe `https://web.cartier-rp.com` (redirect local `127.0.0.1` + cod manual de rezerva; parola nu trece niciodata prin aplicatie).
3. **Ghid de 6 pasi la prima pornire**: explica clar ce face fiecare sectiune si cum revii la setarile originale.
4. **Backup si revenire intr-un click**: fiecare modificare salveaza starea initiala cu checksum SHA-256. Butonul **"Revenire totala la original"** restaureaza toate setarile si fisierele salvate si produce o chitanta verificata.

Rezultatele variaza in functie de hardware, drivere si versiunea sistemului de operare; aplicatia nu promite cifre fixe de FPS si este oferita "ca atare" (AS IS).

## Functionalitati Principale

### 1. Configurare Automata (1 Click)
- Creeaza un Punct de Restaurare pe Windows (daca lipseste).
- Aplica doar optimizarile sigure potrivite sistemului detectat (CPU, GPU, RAM, SSD/HDD).
- Instaleaza **Adoptium Temurin Java 25** (verificat SHA-256) si configureaza preferinta GPU de performanta.
- Creeaza profilul **`crpoptimizer`** (Fabric Loader 0.20.1 / Minecraft 26.3) in launcher-ele detectate si sincronizeaza cele 20 de moduri verificate criptografic (SHA-256 si SHA-512), inclusiv `crpoptimizerengine-1.0.2+mc26.3.jar`, `fastboot26`, `Sodium`, `Lithium`, `FerriteCore`, `ModernFix` si `Raise Sound Limit Simplified`.
- Blocheaza automat modurile problematice (`crppackoptimizer`, `crpengine`, `immediatelyfast`, `entityculling`, `c2me`, `placeholder-api`, `ixeris`).
- Ruleaza Curatarea Sigura pe fisiere temporare fara a atinge lumi, conturi, screenshot-uri sau servere salvate.

### 2. Optimizari Windows 10/11 Reversibile
- Memorie, stocare (NTFS `disablelastaccess`, pagefile adaptat spatiului liber, fara dezactivarea compresiei de memorie Windows).
- Grafica si gaming (Game Mode, MMCSS, dezactivare GameDVR, override DPI pentru `javaw.exe`).
- Retea (ajustari sigure `TCPNoDelay`, stiva TCP `netsh`, fara excluderi antivirus si fara modificari agresive ECN).
- Fara excluderi Windows Defender pentru Java sau folderele launcher-elor.

### 3. Optimizari Native Linux x64
- Afiseaza strict setari compatibile Linux si detecteaza launcher-ele native si Flatpak.
- Ofera pachete `AppImage`, `.deb` si `.tar.gz` plus profil JVM Java 25 optimizat pentru G1GC / Generational ZGC.

### 4. Minecraft, Moduri si Rezolutie 3D
- Sincronizeaza inteligent modurile urmarite in `.crp-managed-mods.json` fara a sterge modurile personale adaugate manual de jucator.
- Elimina automat vechile `crppackoptimizer-*.jar` si `crpengine-*.jar` la actualizare.
- Scrie `config/crpoptimizerengine.json` adaptat la RAM si numar de nuclee (cu pastrarea optiunii `streamerMode`).
- Ofera preseturi grafice (Ultra-Low, Low-End, Balanced, Quality) pastrand tastele, sensibilitatea si limba jucatorului.

### 5. Game Mode si Curatare Sigura
- Suport pentru procesoare hibride Intel (P-core / E-core) pe Windows, restabilind planul de alimentare si prioritatile la inchidere.
- Curatare analizata inainte de stergere (cache temporar si jurnale vechi, fara `saves/`, `config/`, `mods/`, `resourcepacks/` sau `servers.dat`).

## Structura Proiectului

- `src/auth.rs`: conectare browser prin loopback `127.0.0.1`.
- `src/backup.rs`: backup verificat SHA-256 si rollback atomic cu raport de erori.
- `src/prefs.rs`: preferinte persistente (`settings.json`).
- `src/system/`: detectie hardware, drivere GPU, profilare SSD/HDD si suport OS.
- `src/tweaks/`: optimizari reversibile Windows si Linux.
- `src/minecraft/`: launcher-e, Java 25, Fabric 26.3, 20 moduri verificate (`crpoptimizerengine`) si preseturi.
- `src/updater.rs`: verificare HTTPS + SHA-256 pentru actualizari din aplicatie.
- `installer/CRP-Optimizer.iss`: script Inno Setup 6 pentru build-ul Windows.

## Build si Teste

```bash
cargo test
cargo build --release
```

## Licenta

Distribuit sub licenta **Cartier RP Source-Available View-Only** (vezi [LICENSE](LICENSE)). Poti audita codul in scop de transparenta; redistribuirea sau reutilizarea in alte proiecte fara acord scris este interzisa.
