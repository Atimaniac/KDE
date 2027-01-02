# Delfin – stan prac

Notatka do dalszej pracy w Claude Code na komputerze z Windows.

## Stan (0.9.0)

Całość jest w Slint (renderer programowy), egui zostało usunięte. Wyjątek: pulpit
(`src/shell/desktop.rs`) to zwykłe okno Win32 rysowane przez GDI i tak ma zostać.

- `src/slint_shell/`: panel na każdym monitorze (`mod.rs`), dok, launcher i biblioteka (`cosmic.rs`), lista programów
  (`apps.rs`), menu (`flyouts.rs`, `appmenu.rs`), powiadomienia, podpowiedzi i podglądy okien (`extras.rs`), Alt+Tab
  (`switcher.rs`), skróty (`keys.rs`), wirtualne pulpity (`vdesk.rs`).
- `src/shell/`: część systemowa bez interfejsu.
- Okna: `ui/*.slint` i moduł Rusta o tej samej nazwie; wspólne rzeczy w `src/ui.rs`,
  `src/glass.rs` (wygląd), `src/popup.rs` (menu).
- `delfin.exe --shell --snap [--snap-quit]` obok Explorera zapisuje zrzuty okien
  powłoki do bieżącego folderu.

- Własne programy zamiast Windows: `--view` (`src/view.rs`), `--edit` (`src/edit.rs`),
  `--calc` (`src/calc.rs`), archiwa jak foldery (`src/inside.rs`), rejestracja Delfina
  dla tych plików (`src/viewers.rs`). Strony Ustawień, które zastąpiły stare okna Panelu
  sterowania: `src/settings/more.rs`; co wymaga praw administratora, robi
  `delfin.exe --settings-do <argumenty w hex>` (tylko znane polecenia).
- Testy na osobnym, ukrytym pulpicie Windows; powłoka testowa zawsze z `--apart`.

## Domknięcie braków (runda 18, 0.17.0)

- Terminal: `term/prefs.rs` trzyma `terminal.ini` (schematy, profile, skróty), strona `settings/terminal.rs`. Skróty są
  listą `BINDS`; `prefs::chord` zamienia klawisz Slinta na kod Windows. Otwarte okno czyta plik ponownie, gdy wraca na wierzch.
  Domyślna powłoka może być profilem: `term_shell=profile:Nazwa`.
- Klawiatura: `osk.rs`. Nie może być aktywna (`WM_MOUSEACTIVATE`), a winit daje oknom `WS_EX_APPWINDOW`, które trzeba zdjąć,
  inaczej okno stoi w doku. Podpisy z `ToUnicodeEx` z układu okna na wierzchu.
- Pierwsze kroki: `welcome.rs`; powłoka pokazuje je, gdy nie ma ani `panel.ini`, ani `config.ini`, ani pliku `welcomed`.
- Cofanie: `undo.rs`; każde okno (proces) pamięta swoje, pulpit osobno. Kosza Wine nie ma, więc przywracanie z niego jest **niesprawdzone**.
- Wskaźnik: `shell/pointer.rs`. `SetSystemCursor` jest w Wine atrapą: samo potrząśnięcie jest wykrywane, powiększenie **niesprawdzone**.
- `settings/ease.rs`: dostępność, powiadomienia, domyślne aplikacje, wybór karty graficznej (`UserGpuPreferences`).
  Niesprawdzone: lupa i filtry kolorów, `SHOpenWithDialog`, karta graficzna, balans, wielkość wskaźnika.

## COSMIC (jedyny wygląd; gałąź `cosmic` scalona z `main` 1 stycznia 2027)

- Wygląd KDE usunięty: ostatnia wersja z nim to tag `v0.10.8`, ostatni stan z obydwoma to commit `d4fb3aec`. Kafelkowanie: `tiling` w `panel.ini`.
- `ui/cosmic/shell.slint` (pasek, dok, launcher, biblioteka), `src/slint_shell/cosmic.rs`,
  `src/shell/tiling.rs` (układ i animacja okien, z testami), `src/shell/hint.rs` (ramka aktywnego okna).
  Dok przekazuje kliknięcia do jego wywołań.
- Ikony: `tools/cosmic-icons.py`. Wymiary i kolory pochodzą ze źródeł COSMIC z grudnia 2026.
- Sprawdzone pod Wine 9 (obraz, mysz, kafelkowanie, skróty wysyłane jako WM_HOTKEY). **Nie na Windows**:
  przezroczyste rogi doku i okienek (kanał alfa przez DWM), prawdziwe skróty z klawiaturą, kilka monitorów,
  skala inna niż 100%, ramka na Windows 11, płynność przesuwania ciężkich programów.
- Stosy: `tiling::Stack` (drzewo zna tylko okno z przodu), karty: `slint_shell/stackbars.rs`, za oknem chodzą w wątku
  `shell/hint.rs` (`follow_stacks`). Karty leżą tuż *pod* oknem, 24 px wystają, 8 px wypełnia zaokrąglone rogi.
- Obszary robocze: `slint_shell/workspaces.rs`; duże obrazy to miniatury DWM, małe to `State::shots` (`shell/shots.rs`:
  zdjęcie aktywnego okna co 3 s, tylko w pamięci).
- Okienka paska: `slint_shell/applets.rs` buduje wiersze, `ui/cosmic/applets.slint` je rysuje. Foldery biblioteki:
  `shell/appfolders.rs` (`library.txt`). Tryb zasilania: `shell/powermode.rs`, Bluetooth: `shell/bt.rs`.
- Próby w kompilacji testowej: `DELFIN_SAMPLE=1` (przykładowe sieci, Bluetooth, powiadomienia), `DELFIN_DESKS=1`
  (obszary robocze obok explorer.exe).
- Obszary przybywają i znikają: `vdesk::Desks` (stałe numery w `order`, `settle`), kafelki osobno dla obszaru
  (`Tiler::desks`). Przesunięcie: `shell/slide.rs` (miniatury DWM na oknie nad pulpitem; bez nich zmiana od razu).
  Okna innych obszarów: `win::ELSEWHERE`; `win::switch_to` takiego okna zostawia życzenie w `win::WANTED`.
- Win+R / Win+X: `State::mode`, koniec po puszczeniu Win (`Hotkey::WinUp` z haka, w razie czego `watch_mode`).
  Win+mysz: `shell/winmouse.rs`, hak myszy istnieje tylko, gdy Win jest wciśnięty.
- VPN: `shell/vpn.rs` (RAS, łączy `rasdial`, a gdy trzeba hasła – Ustawienia). Słuchawki: `bt::connect` (IKsControl,
  jak w sterowniku dźwięku Bluetooth). **Ani jedno, ani drugie nie było uruchomione na prawdziwym sprzęcie.**
- `DELFIN_SAMPLE=toasts` pokazuje przy starcie dymki i wskaźnik głośności. Numery skrótów `vdesk` (1–23) pokrywają się
  ze zwykłymi: WM_HOTKEY wysłany do wszystkich wątków uruchomi oba.
- Pasek: trzy skrzydła (`Wing` w `shell.slint`), lista apletów i kolejność w `panelcfg::APPLETS` / `wings=` w `panel.ini`;
  menu: `cosmic::configure`. Nowy aplet: nazwa w `APPLETS`, `if name == "…"` w `Wing`.
- Menu okna: `slint_shell/winmenu.rs`; okna na wszystkich obszarach: `Desks::sticky`, przypięte obszary: `Desks::pinned`.
- Lupa i filtry: `shell/zoom.rs` (magnification.dll). **Wine jej nie ma, więc nie widziałem jej w działaniu.**
- Akcent i rogi: `Config::accent`, `corners` → `Theme.cosmic-accent`, `Theme.r-*`.
- Zrzuty: `shoot.rs` + `ui/cosmic/screenshot.slint` (osobny proces `--screenshot --pick`), obrazy i zapis w `screenshot.rs`.
  Ikony trybów narysowane dla Delfina: portal COSMIC jest na GPL-3.
- Parowanie: `bt::look`, `bt::pair` (WinRT, `DeviceInformationCustomPairing`). **Nie uruchamiane na prawdziwym sprzęcie.**
  `DELFIN_SAMPLE=pin` pokazuje pytanie o numer.
- Przeciąganie apletów: `PanelCfg::place_at` (z testem); miejsca apletów zgłasza sam pasek (`applet-placed`).
- Pobieranie: `shell/downloads.rs` (niedokończone pliki w Pobranych, rozmiar i nazwa z bazy `History` przeglądarki,
  otwieranej tylko do odczytu). Firefox nie podaje rozmiaru: pasek bez końca.
- Postęp na doku: `shell/taskbar.rs`. Nasze okno ma właściwość `TaskbandHWND`, więc `ITaskbarList3` programów trafia do
  nas; przekazujemy do Explorera. Nie przekazujemy przycisków pod miniaturą. Program, który zapamiętał pasek Explorera
  przed startem Delfina, pokaże postęp dopiero po swoim restarcie. Własne kopiowanie: `src/taskbutton.rs`.
- Zasobnik obok Explorera: `shell/tray.rs`. Nasze `Shell_TrayWnd` (właściwość `DelfinTray`) leży nad jego oknem i
  podaje mu każdą wiadomość, także `SHAppBarMessage`. Zamknięcie Explorera: `take_over` (**niesprawdzone**: zabicie explorer.exe w Wine
  psuje cały ekran). Gdy uchwytu ikony nie da się
  odczytać (Wine), widać ikonę programu.
- USB i telefony: `shell/devices.rs`, `device.rs` (WPD). `DELFIN_SAMPLE=1` pokazuje przykładowe pobierania i urządzenia.
  **Telefon, bateria, kopiowanie zdjęć i wysuwanie nie były próbowane na prawdziwym sprzęcie.**
- Przejęcie po Explorerze: `shell/takeover.rs`. `ShellAppRuntime.exe` musi dostać okno powłoki **przed** pulpitem
  Delfina (inaczej kończy się kodem 2), więc pulpit czeka na `takeover::ready`, a potem leży tuż nad jego `Progman`
  (`desktop::lowest`). Programy z kluczy Run uruchamia Delfin; znacznik `SessionInfo\<n>\RunStuffHasBeenRun` powstrzymuje
  przed tym tamten program. Przed powrotem Explorera trzeba go zakończyć (`end_host`). Fakty: zgłoszenia projektów
  rustyfiles, explorer.rs i WinRust; kod własny. Okna menu Start, wyszukiwania i powiadomień Windows są chowane (`hush`).
- Strażnik: `shell/guard.rs` (`--shell` uruchamia `--shell --guarded`; w kompilacji bez wpisu w Winlogon: `DELFIN_GUARD=1`).
- Skróty: `shell/keymap.rs` + `settings/keys.rs`, plik `shortcuts.ini`. Hak pyta `keymap::take` o różnice od domyślnych.
- Paski tytułowe: `shell/frames.rs` (atrybuty DWM 20, 33–36; Windows 11).
- `DELFIN_ALONE=1` (kompilacja testowa): udaje, że Explorera nie ma. W Wine X11 nie obniża okna pulpitu, panel trzeba
  podnieść (`xdotool windowraise`); serwer Wine 9 pada przy niektórych skrótach z `RegisterHotKey`.
  **Nie na Windows:** aplikacje ze Sklepu, chowanie okien Windows, kolory pasków. W Wine zamiast `ShellAppRuntime.exe`
  był program zastępczy o tym samym zachowaniu.
- Nie ma: ekranu blokady i UAC (należą do Windows).
- Oprogramowanie: `shell/winget.rs` (tabele winget w każdym języku czyta po linii kresek), `settings/software.rs`. Kolejka
  żyje w oknie Ustawień: po jego zamknięciu kończy się tylko bieżąca instalacja.
- Autostart ze Sklepu: `shell/storetasks.rs` (manifest + `SystemAppData\<rodzina>\<zadanie>\State`).
- Nocne światło: `shell/night.rs` (tablica gamma karty; HDR ją pomija). Compose: `shell/compose.rs` i `keymap::composed`.
- Środkowy przycisk: `shell/primary.rs` (raw input, więc nic nie opóźnia myszy; zaznaczenie przez UI Automation). Wątek
  istnieje tylko, gdy opcja jest włączona, i zatrzymuje się na czas gry. Domyślnie wyłączone: UI Automation włącza
  w przeglądarkach obsługę dostępności, a ta zajmuje pamięć.
  **Niesprawdzone na Windows:** prawdziwy winget, nocne światło, środkowy przycisk, autostart ze Sklepu.
- Różnice od oryginału: paski tytułowe rysuje Windows, rozmycia brak tam, gdzie nie daje go Windows, inne urządzenia
  Bluetooth niż dźwiękowe łączą się same, przy explorer.exe jest jeden obszar.

## Szybkość (pomysły z WinRust, własny kod)

- `src/fast.rs`: kilka plików naraz na SSD, po jednym na HDD; zip na wszystkich rdzeniach, gdy nie ma 7-Zipa.
  Pomiar: `cargo test --release bench_many_files -- --ignored --nocapture`. Na Windows jeszcze nie mierzone.

## Szukanie plików na całym komputerze (`src/search/`)

- `index.rs`: nazwy w pamięci (ok. 76 MB na milion plików), szukanie (milion nazw: poniżej 40 ms), czytanie rekordów USN; z testami.
  Pomiar: `cargo test --release bench_names -- --ignored --nocapture`.
- `service.rs`: usługa `DelfinFileSearch` (`delfin-search.exe --index-service`, kopia programu w
  `Program Files\\Delfin Search`), `FSCTL_ENUM_USN_DATA` na start, potem dziennik zmian. Nic nie zapisuje na dysk.
- Instalacja: `--settings-do search 1` / `0` (szesnastkowo, jak inne zmiany z prawami administratora). Odinstalowanie Delfina też ją usuwa.
- Bezpieczeństwo: usługa nigdy nie startuje z katalogu użytkownika; klient sprawdza, czy po drugiej stronie potoku
  jest ta usługa; usługa z prawami pytającego sprawdza, czy może on wyświetlić katalog każdego wyniku.
- Zmiana protokołu albo usługi: podnieść `search::VERSION`, wtedy Ustawienia zaproponują aktualizację.
- Próba bez usługi (tylko kompilacja testowa): `delfin.exe --index-try C:\\` i `DELFIN_TRY=1` dla powłoki.
- Pod Wine sprawdzone: instalacja, odnowienie, usunięcie, potok, wyniki w launcherze. **Nie na Windows**:
  czytanie prawdziwych dysków NTFS (Wine tego nie ma), sprawdzanie praw (`OpenFileById`), czas i pamięć.

## COSMIC: porównanie ze zdjęciami (runda 8)

Mierzone na zrzutach COSMIC Epoch 1.9 w 1280×800. Poprawione: odstęp ikon paska (34 px), dok 72 px bez obwódki i płaski
w przeglądzie, tytuły okien po lewej, pole szukania 36 px, biblioteka 690 px nad dokiem, okienko kafelkowania, pisanie w przeglądzie.
Animacje porównane tylko ze źródłami (200/150 ms), nie z filmem.

## COSMIC: to, co rysował Windows (runda 9)

- `src/shell/deco.rs`: własny wątek i małe okna Delfina nad cudzymi. Pasek tytułowy (tylko tam, gdzie rysuje go Windows; tak wysoki
  jak tamten), narożniki 12 px (w rogu leży obraz pulpitu; nad innym oknem zostaje narożnik Windows), matowe okna (domyślnie
  wyłączone, tak jak w COSMIC). Przesuwanie robi Delfin sam (`drag`), bo pętla Windows nie rusza z cudzego okna; przyciąganie przez `snap::move_size`.
- `src/shell/anim.rs` (`minimise`, `bring_back`): lot do doku, 320 ms, krzywa i zanikanie jak w cosmic-comp. Tylko gdy minimalizuje
  Delfin (jego przyciski, dok, skróty). Przycisk, który program rysuje sam, daje animację Windows.
- Przezroczystość zapisuje na oknie znacznik `DelfinGlass`; zdejmuje ją koniec powłoki, następny start i strażnik.
- `hint::ours`: okna nakładek; `hint::put_over` wkłada je tuż nad okno (HWND_NOTOPMOST nic nie przesuwa, gdy okno nie jest „zawsze na wierzchu”).
- Próby pod Wine: `Decorated=N`, `Managed=N` w `HKCU\Software\Wine\X11 Driver`, inaczej Wine nie rysuje pasków tytułowych. Kolejność okien
  w X11 bywa wtedy inna niż w Windows. Kompilacja testowa wywraca wineserver przy skrótach z klawiszem Windows; wydanie nie.
- Nie na Windows: wygląd narożników na cieniu DWM, akryl pod oknem, PrintWindow programów z GPU.

## Aplety na doku (runda 13)

- `slint_shell/dockwings.rs`: komórki (`DockCell`) powstają cztery razy na sekundę z tego, co wie pasek tego monitora; kliknięcia idą do
  wywołań paska, a `asks()` mówi okienkom, że mają się otworzyć przy doku. Nowy aplet: także w `cells` i `acted`.
- `dock_wings=` w `panel.ini` (przed programami; za programami). Ten sam aplet może być na pasku i na doku.

## Dok: dodawanie i ruch ikon (runda 17)

- `slint_shell/dockmove.rs`: stan ikon (`mood`: start, wołanie), najmniejsza zmiana listy (`edits`; model nie jest podmieniany, więc ikony
  się przesuwają), przeciąganie z biblioteki i z doku (`shell/carry.rs`), cel OLE (`ole`: na dok LINK, na ikonę COPY, nigdy MOVE).
- `shell/own.rs`: programy z wnętrza delfin.exe (terminal, ustawienia, kalkulator...) mają na doku swoje ikony. Okno dostaje właściwość
  `DelfinProgram` w `ui::install_title_bar`; do tej chwili dok je pomija (`is_pending`, do 1,2 s). Nowy program: wpis w `ALL` i ikona w `assets/`.
- Wine nie ma `SHDoDragDrop`; kompilacja testowa używa wtedy własnego źródła (`dragdrop::trial`).
- Na dok wchodzą: elementy powłoki, lista plików (HDROP), adresy z przeglądarek (`ole::link`) i wpisy AppsFolder (`Given::app`).
  Testy udają dane przeglądarek (`ole::tests::Fake`).
- Czarne okienka pod Wine: `motion::veil` bez DWMWA_CLOAK nakłada pusty obszar i to, co wtedy narysowane, ginie. Po zdjęciu obszaru
  okno rysuje się jeszcze raz. Z cloakiem (Windows) ta droga nie jest używana.
- **Niesprawdzone na Windows:** przeciąganie z Eksploratora i przeglądarek, aplikacje ze Sklepu, wołanie (FlashWindowEx).

## Przegląd (runda 16)

- Ustawienia zapisuje `config::write_whole` (plik obok i zamiana nazwy). Wcześniej program czytający w trakcie zapisu dostawał pusty plik,
  brał wartości domyślne i mógł je zapisać. Nie używać `fs::write` dla plików, które czyta inny proces.
- `pace.rs`: zegary okien zwalniają, gdy nic się nie dzieje; wątek, który coś skończył, woła `pace::nudge()`.
- `plug.rs`: o podłączeniu urządzenia mówi Windows (`CM_Register_Notification`). Menedżer plików pytał co 3 s wszystkie dyski (budził uśpione).
- Terminal: dwa obrazy na zmianę, przerysowane tylko zmienione wiersze (`DELFIN_BENCH=1`, test `speed`).
- **Niesprawdzone na Windows:** powiadomienia o urządzeniach (Wine ich nie daje, tam jest odpytywanie co 6 s).

## Ruch i oszczędność (runda 15)

- Pomiar (`DELFIN_BENCH=1`, test `bench`): Slint rysuje cały dok w 0,1 ms, menedżer plików w 2,5 ms, ze szronem 5,8 ms. To nie on był wolny,
  tylko odpytywanie: krok powłoki co 250 ms. Dlatego renderer programowy zostaje (GPU to sterownik w każdym procesie i dłuższy start).
- `slint_shell/rounds.rs`: krok po sygnale (`win::pulse`, `win::Signal`), sam z siebie co 1 s, co 250 ms tylko gdy coś jest otwarte.
  Nowe źródło zdarzeń musi wołać `win::pulse()`, inaczej czeka do sekundy.
- `glass::watch`: okna same dowiadują się o zmianie `config.ini`; bez szronu ich zegar stoi.
- `shell/motion.rs`: rusza się *obraz* okna (UpdateLayeredWindow, tylko miejsce i przezroczystość), nie okno. `appear`, `vanish`, `cross`
  (przenikanie ekranu: motyw, tapeta, obszary). Po trzech zacinających się animacjach wyłącza się do restartu.
- `DELFIN_SLOW=10` zwalnia animacje (do zdjęć), `DELFIN_LAPS=1` w kompilacji testowej pisze, ile trwają kroki. Przezroczystość widać pod Wine
  tylko z `picom --backend xrender`. Pasek tytułu winecfg bywa pod oknem: to kolejność X11, dla Wine jest na wierzchu.
- **Niesprawdzone na Windows:** ukrywanie przez DWMWA_CLOAK w czasie animacji, płynność, starszy komputer.

## Terminal i ostatnie pliki (runda 14)

- `src/term/`: `vt.rs` (emulator xterm, testy z losowymi bajtami), `pty.rs` (ConPTY, wątki), `draw.rs` (GDI do własnego obrazu; linie i bloki
  ręcznie), `select.rs`, `split.rs`, `keys.rs`, `shells.rs`. Linie mają numery od początku (`dropped`), więc zaznaczenie nie ucieka.
- Zmiana szerokości łamie linie na nowo (`reflow.rs`): historia i ekran osobno, bo konsola Windows nie zna historii i rysuje ekran
  od swojej pierwszej linii. Zaznaczenie, przewinięcie i trafienia szukania idą z tekstem (`places` w `Term::resize`).
  Konsola Wine kończy zawinięte linie twardo, więc tam stare złamania zostają.
- Wine: pierwszy program w pseudokonsoli nie dostaje uchwytów. Próby z `term_shell=cmd.exe /c cmd.exe <CON >CON` w `config.ini`.
  Kolory programów, PowerShell, WSL, vim i mysz w programach **niesprawdzone na Windows** (kolory: `DELFIN_PICTURE=x.ppm cargo test a_picture`).
- Dok: patrz `shell/own.rs` (runda 17). `wt.exe` w przypięciach znaczy
  „terminal”: własny albo Windows Terminal (`own_terminal` w `config.ini`).
- Ostatnie pliki: `recent.rs` (folder Recent Windows), podglądy `files/preview.rs`.

## Motywy, tapety, głośność programów (runda 12)

- Kolory: tylko `palette.rs` (`Config::palette`), stamtąd do `Theme` (`glass.rs`), pasków tytułowych (`deco.rs`) i DWM (`frames.rs`).
  Własne kolory osobno dla trybu jasnego i ciemnego (`own_light`, `own_dark` w `config.ini`).
- Motywy: `themes.rs` (`.delfin-theme` to zip z `theme.ini` i tapetą; `.ron` z COSMIC czyta `from_cosmic`, sprawdzone na prawdziwym
  pliku). Tapety wbudowanych motywów maluje `paint.rs`; `DELFIN_PAINT=folder cargo test paint_all` zapisuje je do obejrzenia.
- Tapety: `wall.rs` (`wallpapers.ini`). Wspólna jest ustawieniem Windows, własne monitorów tylko Delfina; gdy pulpit rysuje Explorer,
  dostaje je przez `IDesktopWallpaper` (**niesprawdzone**, Wine tego nie ma). Na monitorach poza głównym `desktop.rs` ma okna
  `DelfinDesktopBack`.
- Dwa monitory pod Wine: `Xephyr :78 -screen 1280x800 -screen 1000x800 +xinerama` i `UseXRandR=N` w `HKCU\Software\Wine\X11 Driver`.
- Polskie litery w nazwach plików pod Wine tylko z `LC_ALL=C.UTF-8`.

## Przegląd i pomiary (runda 10)

- Pod Wine główny wątek każdego programu na winit zajmuje ok. 40-50% procesora w spoczynku (pusty przykład winit też): Wine zgłasza
  QS_PAINT, którego nie ma. To nie jest pętla Delfina. Własny krok co 250 ms trwa pod Wine średnio 3,6 ms (ok. 1,5%).
- Testy pod Wine przechodzą wszystkie; trzy pomijają to, czego Wine nie ma (`win::wine`).
- Po powrocie do Explorera z powodu awarii strażnik zdejmuje kolory pasków (`frames::forget_all`) i przezroczystość.

## Nie sprawdzone w działaniu

Powłoka bez Explorera po przeniesieniu na Slint: zasobnik, przejęcie klawisza Windows,
wirtualne pulpity, pulpit z ikonami, programy startowe. Także: przeciąganie plików,
kończenie procesów w Menedżerze zadań, instalacja i odinstalowanie.
Nowe strony Ustawień oglądane, ale nic w nich nie było zmieniane na prawdziwym systemie
(adresy IP, zapora, zegar, formaty, układy klawiatury, drukarki, usuwanie haseł).
