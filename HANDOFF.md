# Delfin – stan prac

Notatka do dalszej pracy w Claude Code na komputerze z Windows.

## Stan (0.9.0)

Całość jest w Slint (renderer programowy), egui zostało usunięte. Wyjątek: pulpit
(`src/shell/desktop.rs`) to zwykłe okno Win32 rysowane przez GDI i tak ma zostać.

- `src/slint_shell/`: panel na każdym monitorze (`mod.rs`), launcher, pełnoekranowe
  Start (`start.rs`), menu, kalendarz i mikser (`flyouts.rs`), szybkie ustawienia,
  powiadomienia, odtwarzacz, podpowiedzi i podglądy okien (`extras.rs`), Alt+Tab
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

## Wygląd COSMIC (gałąź `cosmic`)

- Przełącznik: `cosmic` w `config.ini` (Ustawienia › Personalizacja), kafelkowanie: `tiling` w `panel.ini`.
- `ui/cosmic/shell.slint` (pasek, dok, launcher, biblioteka), `src/slint_shell/cosmic.rs`,
  `src/shell/tiling.rs` (układ i animacja okien, z testami), `src/shell/hint.rs` (ramka aktywnego okna).
  Pasek to zwykły `Panel` z `cosmic: true`; dok przekazuje kliknięcia do jego wywołań.
- Ikony: `tools/cosmic-icons.py`. Wymiary i kolory pochodzą ze źródeł COSMIC z grudnia 2026.
- Sprawdzone pod Wine 9 (obraz, mysz, kafelkowanie, skróty wysyłane jako WM_HOTKEY). **Nie na Windows**:
  przezroczyste rogi doku i okienek (kanał alfa przez DWM), prawdziwe skróty z klawiaturą, kilka monitorów,
  skala inna niż 100%, ramka na Windows 11, płynność przesuwania ciężkich programów.
- Do zrobienia: stosy okien (Win+S), widok obszarów roboczych jak w COSMIC (teraz jest przegląd okien Delfina),
  aplety dokładnie jak w oryginale (teraz okienka Delfina w kolorach COSMIC), własne katalogi w bibliotece.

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

## Nie sprawdzone w działaniu

Powłoka bez Explorera po przeniesieniu na Slint: zasobnik, przejęcie klawisza Windows,
wirtualne pulpity, pulpit z ikonami, programy startowe. Także: przeciąganie plików,
kończenie procesów w Menedżerze zadań, instalacja i odinstalowanie.
Nowe strony Ustawień oglądane, ale nic w nich nie było zmieniane na prawdziwym systemie
(adresy IP, zapora, zegar, formaty, układy klawiatury, drukarki, usuwanie haseł).
