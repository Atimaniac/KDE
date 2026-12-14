# Delfin – stan prac

Notatka do dalszej pracy w Claude Code na komputerze z Windows.

## Co jest na gałęzi

1. `--shell-slint`: powłoka w Slint (`src/slint_shell/`, `ui/panel.slint`):
   panel na każdym monitorze, launcher, zasobnik, układ klawiatury, zegar,
   własne wirtualne pulpity (`vdesk.rs`), reakcja na blokadę, uśpienie, RDP
   i zmianę monitorów (`src/shell/sysevents.rs`). Tryb `--snap` zapisuje
   zrzuty panelu i launchera do bieżącego folderu.
2. Menedżer plików (jeszcze egui, `src/app.rs`):
   - przeciągnij i upuść przez powłokę Windows (`src/dragdrop.rs`),
   - menu Explorera „Pokaż więcej opcji”, Shift+PPM, Shift+F10 (`src/nativemenu.rs`),
   - start z plikiem lub `/select,ścieżka` otwiera folder z zaznaczonym plikiem.
3. Powłoka (egui i Slint):
   - przechwytywanie okien Eksploratora („Pokaż w folderze”) – `src/shell/explorer_catch.rs`,
   - kliknięcie w powiadomienie i przyciski akcji – `src/shell/toast_activate.rs`
     (argumenty z `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`).

## Stan

- Commit `0805c1a` i `6d1e4b2` (panel + launcher) były zbudowane i uruchomione
  na Windows 10: ok. 42 MB pamięci roboczej, 0,07% CPU bezczynnie.
- Punkty 1–3 kompilują się na Windows (`cargo check` czysty, 4 ostrzeżenia).
  Sprawdzone w działaniu: start `--shell-slint --snap` obok Explorera.
  **Nie sprawdzone w działaniu:** drag and drop, menu Explorera, „Pokaż w
  folderze”, aktywacja powiadomień, zasobnik i wirtualne pulpity bez Explorera.
- Panel Slint ma menu pod prawym przyciskiem (zadanie, przypięta aplikacja,
  pusty pasek) i kalendarz po kliknięciu w zegar (`src/slint_shell/flyouts.rs`).
- Rozwój idzie na gałęzi `main`, w Slint.

## Do zrobienia potem

- Panel Slint: szybkie ustawienia, centrum powiadomień, Alt+Tab, pulpit z ikonami.
- Menedżer plików w Slint, potem Ustawienia, Menedżer zadań, Menedżer urządzeń,
  Właściwości, Kosz. Na końcu usunąć `eframe` i przełączyć `--shell` na Slint.
- Porównać zużycie z wersją egui (`delfin-egui.exe` w `C:\KDE-main`), gdy Slint
  będzie miał te same elementy.
