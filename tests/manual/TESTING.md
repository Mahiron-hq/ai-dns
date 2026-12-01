# Ручное тестирование AI-DNS

## Русский

Скрипты сессии записывают всё: каждое действие AI-DNS с его логом, состояние системы до и после,
различия и ваши заметки после каждого шага. Всё сохраняется в `tests/manual/sessions/<дата_время>/`:

| Файл | Что в нём |
|---|---|
| `journal.txt` | Ход сессии: шаги, коды завершения, ваши заметки |
| `transcript.txt` | Всё, что было в окне (только Windows) |
| `00-initial`, `99-final` | Состояние в начале и в конце |
| `NN-<действие>/before`, `after` | Состояние до и после шага. Windows: DNS всех адаптеров (IPv4 и IPv6, статические и действующие), IPv6, маршруты по умолчанию, NRPT, DoH-шаблоны, политики браузеров, `hosts`, папки `%ProgramData%\AI-DNS` и старой `AIDNS`, `ledger.json`, `settings.json`, задание проверки, VPN/zapret. Linux: `resolvectl`, drop-in, `resolv.conf`, политики браузеров, `hosts`, `/var/lib/ai-dns`, `ledger.json`, `/etc/ai-dns/settings.json`, таймер проверки, маршруты, VPN/zapret |
| `NN-<действие>/diff.txt` | Что изменилось за шаг |
| `NN-<действие>/logs/` | Логи AI-DNS этого шага |

Папка `sessions` в Git не попадает. В ней адреса DNS, имена адаптеров и строки `hosts` вашего
компьютера, поэтому выкладывать её целиком не стоит. Для подробного лога включите «Подробный
лог» в настройках («Дополнительно»).

### Запуск

**Windows**, из окна PowerShell **от имени администратора** в папке репозитория:

```powershell
powershell -ExecutionPolicy Bypass -File .\tests\manual\Start-TestSession.ps1
```

Перед сессией соберите свежую версию: `cargo build --release -p ai-dns`. Скрипт берёт `target\release\ai-dns-cli.exe`, затем `target\debug`, затем установленную копию;
другой путь: `-Cli <путь>`. Пункт `window` открывает окно программы и ждёт, пока вы его закроете.

`-SelfTest` только проверяет, что состояние системы читается полностью (это делает и CI).

**Linux**: `sudo tests/manual/start-test-session.sh [путь к ai-dns-cli]`.

Сначала скрипт попросит описать обстановку (VPN, zapret, какая сеть). Затем выбирайте действия
цифрами; после каждого скрипт покажет путь к `diff.txt` и спросит, что вы увидели. `N` добавляет
заметку в любой момент, `0` завершает сессию.

### Сценарии для 4.0.0

Выполняйте по порядку в одной сессии, номер пункта меню в скобках.

1. **Проверка без изменений (5, `enable --test-only`).** В `diff.txt` – «No differences.».
2. **Пробный запуск (6, `enable --dry-run`).** Меняются только логи; DNS, NRPT, DoH, политики и
   `hosts` не меняются.
3. **Включение (1, `enable`).** Итог зелёный. По умолчанию (бережный режим) в `diff.txt` появляются
   правила NRPT с меткой `AIDNS` (в Linux – drop-in), политики браузеров, при Windows 11 –
   DoH-шаблоны; DNS адаптеров не меняется. Если был включён AI-DNS 3.x, в `ledger.json` видны его
   изменения, а папка `AIDNS` удаляется после успешного выключения.
4. **Состояние (2, `status`).** В конце «Итог: AI-DNS ВКЛЮЧЁН», обязательные сервисы работают,
   `diff.txt` пустой. Затем ещё раз **включение (1)**: программа отвечает, что уже включено, и
   ничего не меняет.
5. **Сервисы в браузере.** Не перезапуская браузер, обновите страницы (F5) и откройте ChatGPT, Claude и Gemini. Запишите
   заметкой (`N`), что открылось.
6. **Повторный подбор (4, `update`).** Сервер меняется только если нашёлся рабочий.
7. **Выключение (3, `disable`).** `99-final` совпадает с `00-initial` (кроме логов). Без
   перезапуска браузера обновите страницы: сайты снова открываются так же, как без AI-DNS.
8. **Окно (9).** Пройдите вводные шаги, включите и выключите из окна, откройте настройки.
   Проверьте, что всё понятно и помещается в окно, в том числе самое маленькое. Если включить
   автопроверку, задание проверки есть в системе, только пока AI-DNS включён.

Дополнительно, если есть время:

9. **Чужая политика.** До шага 3 выполните
   `reg add HKLM\SOFTWARE\Policies\Google\Chrome /v DnsOverHttpsMode /t REG_SZ /d off /f`, затем шаги
   3 и 7. После выключения значение должно остаться. Уберите его:
   `reg delete HKLM\SOFTWARE\Policies\Google\Chrome /v DnsOverHttpsMode /f`.
10. **Прерванный запуск.** Во время шага 3 закройте окно консоли. Следующий `enable` сначала
    откатывает незавершённое («Прошлый запуск был прерван»).
11. **Полный режим.** В настройках «Дополнительно» выберите «Все сайты», выполните шаги
    3 и 7: меняются DNS адаптеров и IPv6, после выключения всё возвращается.

Когда закончите, скажите, какую папку сессии смотреть.

## English

The session scripts record a manual test: every AI-DNS action with its log, the system state
before and after it, the differences, and the tester's notes, in
`tests/manual/sessions/<date_time>/`.

- **Windows**, from an administrator PowerShell window:
  `powershell -ExecutionPolicy Bypass -File .\tests\manual\Start-TestSession.ps1 [-Cli <path>]`
- **Linux**: `sudo tests/manual/start-test-session.sh [path to ai-dns-cli]`

Pick actions by number, add notes with `N`, finish with `0`. The `sessions` folder is ignored by Git
and contains machine details, so do not publish it as is. The scenarios above (test only, dry run,
enable, status, the services in a browser, update, disable, the window, and the extra ownership,
interruption and full-mode checks) are the release checklist.
