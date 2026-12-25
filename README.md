<div align="center">

# AI-DNS

---

<p align="center">
<b>Подбор рабочего smart DNS для ChatGPT, Claude, Gemini и других AI-сервисов с точным откатом</b><br>
<b>Finds a working smart DNS for ChatGPT, Claude, Gemini and other AI services, with exact rollback</b>
</p>

<p align="center">
<a href="https://github.com/Mahiron-hq/ai-dns/releases"><img src="https://img.shields.io/github/v/release/Mahiron-hq/ai-dns?style=flat-square&filter=!v3.1.2" alt="Release"></a>
<a href="https://github.com/Mahiron-hq/ai-dns/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Mahiron-hq/ai-dns/ci.yml?branch=main&style=flat-square&label=CI" alt="CI"></a>
<a href="LICENSE"><img src="assets/badges/license.svg" alt="License"></a>
<a href="#установка"><img src="assets/badges/platform.svg" alt="Platform"></a>
<a href="https://www.rust-lang.org"><img src="assets/badges/rust.svg" alt="Rust"></a>
<a href="https://github.com/Mahiron-hq/ai-dns/releases"><img src="https://img.shields.io/github/downloads/Mahiron-hq/ai-dns/total?style=flat-square" alt="Downloads"></a>
</p>

<p align="center">
<a href="https://github.com/Mahiron-hq/ai-dns/releases"><img src="assets/badges/download.svg" alt="Download"></a>
</p>

<p align="center">
<b><a href="#русский">Русский</a></b> · <b><a href="#english">English</a></b>
</p>

</div>

---

## Русский

Smart DNS отвечает на запросы к сервисам с региональными ограничениями адресом своего прокси, и
ChatGPT, Claude и Gemini видят регион прокси, а не ваш. Таких серверов много, они появляются и
исчезают. AI-DNS за минуту проверяет все известные серверы, открывает каждый сервис через прокси,
который сервер действительно выдаёт, и включает лучший. Всё, что программа меняет, она записывает и
при выключении возвращает именно это, не трогая того, что сделали вы или другие программы.

Новости и планы – в [Telegram-канале](https://t.me/mahiron_hq).

> **Перед началом.** Выбранный smart DNS видит домены сервисов, которые через него идут. DNS меняет
> регион, который видит сервис, но не ваш аккаунт: заблокированный аккаунт останется
> заблокированным. Если провайдер сбрасывает соединения по имени сайта (фильтрация ТСПУ), DNS не
> поможет, и AI-DNS прямо об этом скажет.

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo-app-ru-dark.gif">
  <img src="docs/demo-app-ru-light.gif" width="370" alt="Окно AI-DNS: включение, настройки и выключение">
</picture>

</div>

### Содержание

- [Возможности](#возможности)
- [Установка](#установка)
- [Как пользоваться](#как-пользоваться)
- [Что меняется в системе](#что-меняется-в-системе)
- [Как это работает](#как-это-работает)
- [zapret, GoodbyeDPI, VPN](#zapret-goodbyedpi-vpn)
- [Переход с 1.x](#переход-с-1x)
- [Частые вопросы](#частые-вопросы)
- [Благодарности](#благодарности)
- [Изменения](#изменения)
- [Конфиденциальность и безопасность](#конфиденциальность-и-безопасность)
- [Сборка из исходников](#сборка-из-исходников)

### Возможности

- Одна кнопка «Включить»: поиск, проверка и включение лучшего сервера с запасным.
- По умолчанию через smart DNS идут только домены проверяемых сервисов, остальной интернет
  работает через ваш обычный DNS.
- Настоящая проверка: каждый сервис открывается через прокси сервера, проверяются регион, ответы
  API, сертификаты, сбросы TLS и обрывы на середине загрузки.
- Точный откат: записывается каждое изменение, и выключение возвращает только то, что изменила
  программа.
- Уживается с zapret, GoodbyeDPI, VPN и локальными DNS-прокси: при них программа сама переходит
  в бережный режим и предупреждает о возможных конфликтах.
- Перехват DNS провайдером распознаётся, и тогда серверы проверяются и используются через
  DNS-over-HTTPS.
- Автоматическая проверка по расписанию с окном, в котором её можно сразу остановить или выключить.
- Окно и командная строка, русский и английский язык.

### Установка

**Windows.** Скачайте `ai-dns-<версия>-windows-x64-setup.exe` (или `-arm64-setup.exe` для
компьютеров на ARM) из [раздела релизов](https://github.com/Mahiron-hq/ai-dns/releases) и
запустите. Установщик предлагает ярлыки, добавление команды `ai-dns` в `PATH` (включено) и
запуск вместе с Windows (выключено). Тихая установка:
`ai-dns-<версия>-windows-x64-setup.exe /SILENT /TASKS="startmenuicon,addtopath,autostart"`.
Без установки: архив `ai-dns-<версия>-windows-x64.zip`, распакуйте и запустите `AI-DNS.exe`.

**Linux.** Пакеты `.deb` (Ubuntu, Debian, Mint) и `.rpm` (Fedora) ставятся обычным способом,
например `sudo apt install ./ai-dns-<версия>-linux-x64.deb`. Для остальных систем есть архив
`.tar.gz`. Окно запускается командой `ai-dns-gui` или из меню, командная строка – `ai-dns`.
Окно работает от обычного пользователя и для каждого изменения спрашивает пароль администратора
через polkit. Таймер автоматической проверки ставится только для программы из пакета.

Проверить файл можно по `SHA256SUMS.txt` из того же релиза и по подписи сборки GitHub:
`gh attestation verify <файл> -R Mahiron-hq/ai-dns`.

### Как пользоваться

При первом запуске окно в три шага спросит, какие сервисы нужны, и предложит включить. Сверху на
главном экране – состояние и одна большая кнопка: «Включить» или «Выключить». Под ней список
сервисов: зелёная точка – открывается, жёлтая – проверьте после входа, красная или серая – не
открывается. Ниже «Проверить сайты» (ничего не меняет) и «Подобрать заново» (видна, пока AI-DNS
включён): берёт свежие списки и переключается, только если нашёлся рабочий сервер. Перезапускать
браузер после включения и выключения обычно не нужно: программа сама закрывает старые соединения с
AI-сервисами, открытую страницу достаточно обновить. Если закрыть соединения не удалось, она
попросит перезапустить браузер. Окно повторяет светлую или тёмную тему системы.

Окну нужны права администратора, их запрос появляется один раз при запуске.

**Значок в трее (Windows).** Он появляется при открытии программы и остаётся, когда окно
закрыто. Цвет точки показывает состояние: зелёная – включён, серая – выключен, красная – что-то
не так, жёлтая – идёт работа. Щелчок открывает окно, а в меню по правой кнопке можно включить или
выключить, проверить сайты, остановить начатое, отключить автопроверку и выйти.

**Выход** из меню закрывает значок и окно и **выключает AI-DNS**: когда программы нет ни возле
часов, ни на панели задач, она ничего не делает. Это можно отключить настройкой «Выключать AI-DNS
при выходе», тогда настройки DNS останутся. Если AI-DNS включён, автозапуск выключен, а
компьютер перезагрузили, AI-DNS выключится при следующем входе в систему (только в установленной
версии; распакованная из архива копия этого не умеет и предупреждает об этом в настройках).

Переключатель **«Запускать вместе с Windows»** возвращает значок при каждом входе в систему без
запроса прав. Он доступен только в версии, установленной установщиком: в обычной папке другая
программа могла бы подменить файл и получить права администратора.

**Настройки** – одна страница: режим каждого сервиса («нужен обязательно», «по возможности»,
«не нужен»), запуск и окно (автозапуск, что делать при сворачивании – оставить на панели задач или
убрать к часам, выключение при выходе), автопроверка, язык и помощь. Внизу свёрнут раздел
«Дополнительно»: режим применения, что менять в системе, записи `hosts`, свои домены и серверы,
исключённые адреса, закреплённый провайдер, папка логов и перенос настроек из 1.x.

**Автопроверка** выключена, пока вы её не включите, и идёт, только пока AI-DNS включён. В Windows
проверки делает значок в трее: после запуска, каждые несколько часов и один раз после
выключения VPN. Окна не всплывают, о поломке сообщает уведомление. В Linux работает таймер systemd.

**Фоновая проверка** идёт, пока AI-DNS включён: каждые 15 минут статус сервисов тихо обновляется
в фоне (в трее или свёрнутом окне) и подхватывается окном и списком сервисов, без уведомлений.
Пока AI-DNS выключен, делается одна проверка за всё время. Уведомления и автопереподбор при сбое
по-прежнему зависят от настроек «Автопроверки»; кнопка «Проверить» запускает проверку сразу.

**Режимы сервисов.** Сервер выбирается, только если он открывает каждый сервис из группы
**«нужен обязательно»** (сам или через отдельный маршрут). Сервисы **«по возможности»**
учитываются при выборе. По умолчанию обязательны ChatGPT и Claude; GitHub Copilot и Cursor
стоят «по возможности»; Microsoft Copilot и Grok не проверяются, пока вы их не включите.

**Командная строка** (`ai-dns` в установленной версии для Windows и в Linux; в переносном архиве
для Windows – `ai-dns-cli.exe`). Установщик кладёт команду `ai-dns.exe` в подпапку `bin` и, если
отмечен этот пункт, добавляет её в системный `PATH`, чтобы `ai-dns` работал в любой консоли; при
удалении запись убирается. Без команды `ai-dns` показывает краткую справку, `ai-dns --help` – все
команды и параметры:

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo-windows-ru-dark.gif">
  <img src="docs/demo-windows-ru-light.gif" width="640" alt="ai-dns enable, check и disable в Windows Terminal">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo-linux-ru-dark.gif">
  <img src="docs/demo-linux-ru-light.gif" width="640" alt="ai-dns enable, check и disable в Linux">
</picture>

</div>

| Команда | Что делает |
|---|---|
| `enable` | Найти лучший сервер и включить; если AI-DNS уже включён и всё работает, ничего не меняет. `--test-only` только проверяет и ничего не пишет, `--dry-run` пишет в лог то, что изменил бы |
| `update` | Скачать списки заново и переключиться, только если найден рабочий сервер |
| `disable` | Вернуть всё, что изменила программа. `--full` дополнительно, после подтверждения, сбрасывает адаптеры, которые смотрят на smart DNS без записи, и удаляет закомментированные строки `hosts` |
| `status` | Показать настройки и проверить каждый сервис, `--json` для скриптов |
| `report` | Сохранить архив для поддержки: логи, настройки и записи изменений без имени компьютера и пользователя |

Общие ключи: `--language ru|en`, `--non-interactive`. Коды завершения: 0 успешно, 1 ошибка,
2 нет рабочего сервера (ничего не изменено), 3 завершено с замечаниями, 4 уже идёт другой
запуск, 5 прервано, 6 отменено.

### Что меняется в системе

| Что | Windows | Linux |
|---|---|---|
| Маршрут доменов сервисов (по умолчанию) | правила NRPT с меткой `AIDNS` | `/etc/systemd/resolved.conf.d/ai-dns.conf` с доменами маршрутизации |
| DNS адаптеров (полный режим) | основной и запасной сервер на адаптерах со шлюзом | весь DNS через drop-in или `/etc/resolv.conf` |
| IPv6 (полный режим) | выключается там, где AAAA-ответы шли бы мимо прокси | не меняется |
| DNS-over-HTTPS | шаблоны DoH Windows 11 для выбранных серверов | не меняется |
| «Безопасный DNS» браузеров | политики Chrome, Chromium, Edge, Brave, Firefox | `ai-dns.json` в каталогах политик Chrome, Chromium, Edge, Brave |
| Записи `hosts` для сервисов | комментируются меткой `# AIDNS-disabled:` | так же |
| Данные программы | `%ProgramData%\AI-DNS` | `/var/lib/ai-dns`, настройки в `/etc/ai-dns` |

Политики браузеров выключают их «безопасный DNS» для всех сайтов, а не только для AI-сервисов.
IPv6 в полном режиме выключается на адаптере целиком. Оба пункта показываются в окне
подтверждения перед изменением.

Всё, кроме данных программы, можно отключить в настройках. Каждое изменение записывается до того,
как сделано, и подтверждается после. Если запуск прервался, следующий сначала откатывает
незавершённое. Откат возвращает настройку, только если в ней всё ещё стоит значение AI-DNS; если её
поменяли после включения, она остаётся как есть, и программа сообщает об этом. DNSSEC и
DNS-over-TLS в Linux не трогаются, VPN и виртуальные адаптеры тоже.

### Как это работает

1. **Списки серверов.** Встроенный подписанный список объединяется со списком из этого
   репозитория (проверяется подпись Ed25519) и, если включено, с общим списком
   [DnsSwitch](https://github.com/WhIteGh0s1/DnsSwitch). Списки кэшируются на 6 часов, устаревший
   кэш используется не дольше 14 дней.
2. **Эталонные ответы.** Каждый сервис разрешается через публичные DNS, чтобы отличать прокси от
   прямого ответа.
3. **Опрос.** Все серверы опрашиваются параллельно; при перехвате порта 53 используется
   DNS-over-HTTPS.
4. **Проверка сервисов.** Каждый сервис открывается по адресу, который выдал сервер: регион
   Cloudflare, ответы API, сертификаты, сбросы и зависания загрузки. По непроверенному соединению
   ничего не отправляется.
5. **Выбор и применение.** Лучший сервер, открывающий все обязательные сервисы, становится
   основным, следующий – запасным. Сервисы, которые основной не открывает, направляются на другой
   сервер отдельным маршрутом. После применения каждый сервис проверяется ещё раз через системный DNS.

### zapret, GoodbyeDPI, VPN

Если запущен zapret, GoodbyeDPI, ByeDPI, SpoofDPI, Cloudflare WARP или локальный DNS-прокси,
AI-DNS не трогает DNS адаптеров и направляет через smart DNS только домены сервисов. Если в
списке хостов zapret есть домены сервисов, программа предупредит: такие соединения пойдут
через zapret мимо прокси. Включённый VPN может вести трафик в обход smart DNS, об этом тоже будет
предупреждение.

### Переход с 1.x

Ставьте 2.0 поверх. Окно покажет, что включён AI-DNS 1.x: при первом включении или выключении
программа примет изменения 1.x под свой учёт, и «Выключить» вернёт и их. Настройки 1.x переносятся
в «Дополнительно» → «Перенос настроек из AI-DNS 1.x». Старую папку 1.x после этого можно удалить.

### Частые вопросы

**Браузер пишет «Управляется вашей организацией».** Это из-за политики, которая выключает
встроенный «безопасный DNS» браузера: иначе браузер ходил бы в обход системного DNS. После
выключения AI-DNS надпись пропадает. Политику можно не ставить: «Дополнительно» → «Что программе
разрешено менять».

**Не заблокируют ли мой аккаунт?** Условия ChatGPT, Claude, Gemini и других сервисов ограничивают
страны, из которых ими можно пользоваться, и аккаунт может быть ограничен. Проверьте условия
сервиса перед использованием. AI-DNS не предназначена для доступа к ресурсам, заблокированным по
закону, и такие ресурсы в список не добавляются.

**Gemini открывается, но пишет «пока недоступен в вашем регионе» (1060).** Сайт Gemini после
входа в аккаунт проверяет регион сам: снаружи это не проверить и сменой DNS не исправить. Поэтому
Gemini помечается как «скорее всего работает», а не «работает».

**После включения сервис всё ещё не открывается.** Обновите страницу. Если не помогло,
перезапустите браузер полностью, включая фоновые процессы, а затем нажмите «Подобрать заново».

**Windows показывает предупреждение SmartScreen.** Файлы пока не подписаны сертификатом. Проверить
их можно по `SHA256SUMS.txt` и командой `gh attestation verify`.

**Как полностью удалить?** Нажмите «Выключить», затем удалите программу через «Приложения»
Windows или пакетный менеджер. Удаление само выполняет выключение (в Windows, если оно не удалось, удаление останавливается; в Linux пакет удаляется, а запись изменений и копия `ai-dns` остаются в `/var/lib/ai-dns`, чтобы закончить откат командой `sudo /var/lib/ai-dns/ai-dns disable`), убирает значок, автозапуск, таймер проверки и запись в `PATH` и спрашивает, сохранить ли настройки и журналы (по умолчанию они сохраняются). Ярлык «Uninstall AI-DNS» лежит и в папке установки.

### Благодарности

Идея Linux-версии впервые появилась в форке [Zortran/ai-dns](https://github.com/Zortran/ai-dns),
спасибо его автору. Linux-версия в AI-DNS 2.0 написана заново, с учётом опыта этого форка.

### Изменения

Все изменения по версиям – в [CHANGELOG.md](CHANGELOG.md).

### Конфиденциальность и безопасность

Программа ничего не отправляет автору: см. [PRIVACY.md](PRIVACY.md). Об уязвимостях сообщайте по
[SECURITY.md](SECURITY.md), как помочь проекту – в [CONTRIBUTING.md](CONTRIBUTING.md).

### Сборка из исходников

Нужен Rust stable. `cargo build --release -p ai-dns` собирает `AI-DNS` и `ai-dns-cli`,
`cargo test --workspace` запускает тесты, `cargo run -p xtask -- dist` собирает файлы релиза
(в Windows нужен [Inno Setup 6](https://jrsoftware.org/isinfo.php)). В Linux для окна нужны
`libxkbcommon-dev` и `libwayland-dev`. Сборка для ARM64 на Windows требует clang из LLVM
(для `ring`).

---

## English

A smart DNS answers queries for region-restricted services with the address of its own proxy, so
ChatGPT, Claude and Gemini see the proxy's region instead of yours. There are many such servers,
and they come and go. AI-DNS checks every known server in about a minute, opens each service
through the proxy that the server really returns, and turns the best one on. It records every
change it makes and, when turned off, reverts exactly those, leaving alone what you or other
programs changed.

News and plans are posted in the [Telegram channel](https://t.me/mahiron_hq) (in Russian).

> **Before you start.** The chosen smart DNS sees the domains of the services routed through it.
> DNS changes the region a service sees, not your account: a blocked account stays blocked. If
> your provider resets connections by site name (DPI filtering), DNS cannot help, and AI-DNS says
> so.

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo-app-en-dark.gif">
  <img src="docs/demo-app-en-light.gif" width="370" alt="The AI-DNS window: turning on, settings and turning off">
</picture>

</div>

### Contents

- [Features](#features)
- [Install](#install)
- [Usage](#usage)
- [What changes in the system](#what-changes-in-the-system)
- [How it works](#how-it-works)
- [zapret, GoodbyeDPI, VPN](#zapret-goodbyedpi-vpn)
- [Moving from 1.x](#moving-from-1x)
- [FAQ](#faq)
- [Thanks](#thanks)
- [Changelog](#changelog)
- [Privacy and security](#privacy-and-security)
- [Build from source](#build-from-source)

### Features

- One "Turn on" button: search, checks, and the best server with a fallback.
- By default only the checked services' domains go to the smart DNS; everything else keeps your
  usual DNS.
- Real checks: every service is opened through the server's proxy, with region, API answers,
  certificates, TLS resets and stalled downloads checked.
- Exact rollback: every change is recorded, and turning off reverts only what the program changed.
- Works next to zapret, GoodbyeDPI, VPNs and local DNS proxies: it switches to a careful mode on
  its own and warns about conflicts.
- DNS interception by the provider is detected, and servers are then checked and used over
  DNS-over-HTTPS.
- A system tray icon (Windows) with quick control and quiet automatic checks.
- A window and a command line, in English and Russian.

### Install

**Windows.** Download `ai-dns-<version>-windows-x64-setup.exe` (or `-arm64-setup.exe` for ARM
computers) from the [releases page](https://github.com/Mahiron-hq/ai-dns/releases) and run it.
Setup offers shortcuts, adding the `ai-dns` command to `PATH` (on) and starting with Windows
(off). Silent install:
`ai-dns-<version>-windows-x64-setup.exe /SILENT /TASKS="startmenuicon,addtopath,autostart"`.
Portable: unpack `ai-dns-<version>-windows-x64.zip` and run `AI-DNS.exe`.

**Linux.** Install the `.deb` (Ubuntu, Debian, Mint) or `.rpm` (Fedora) package as usual, for
example `sudo apt install ./ai-dns-<version>-linux-x64.deb`. Other systems can use the `.tar.gz`
archive. Start the window with `ai-dns-gui` or from the menu; the command line is `ai-dns`.
The window runs as your user and asks for the administrator password through polkit for each
change. The automatic check timer is set up only for the program installed from a package.

Check a file against `SHA256SUMS.txt` from the same release and the GitHub build attestation:
`gh attestation verify <file> -R Mahiron-hq/ai-dns`.

### Usage

On the first start a three-step guide asks which services you need and offers to turn AI-DNS on.
After that one big button does the main job: "Turn on" or "Turn off". The card at the top shows
whether AI-DNS is on, what works and through which server, and a line under each button says what
it does. "Check the sites" changes nothing. "Find again" (shown while AI-DNS is on) downloads
fresh lists and switches only if a working server is found. A browser restart is usually
not needed after turning on or off: the program closes the old connections to the AI services
itself, and reloading an open page is enough. If it cannot close them, it asks for a restart.

The window needs administrator rights and asks for them once, at start.

**The system tray icon (Windows).** It appears when the program is opened and stays after
the window is closed. The colour of its dot shows the state: green is on, grey is off, red means
something is wrong, yellow means work in progress. A click opens the window; the right-click menu
turns AI-DNS on or off, checks the sites, stops a running action, switches automatic checks off
and quits.

**Quit** in that menu closes the icon and the window and **turns AI-DNS off**: when the program is
neither in the system tray nor on the taskbar, it does nothing. The "Turn AI-DNS off when quitting"
setting changes that, and then the DNS settings stay. If AI-DNS is on, autostart is off and the
computer is restarted, AI-DNS is turned off at the next sign-in (installed version only; a copy
unpacked from the archive cannot do this and says so in the settings).

The **"Start with Windows"** switch brings the icon back at every sign-in without a rights prompt.
It works only in the version put in place by the installer: in an ordinary folder another program
could replace the file and get administrator rights.

**Settings** are one page: the mode of each service (required, preferred, not checked), start and
window (autostart, whether minimizing keeps the window on the taskbar or hides it next to the
clock, turning off on quit), automatic checks, language and help. The "Advanced" section at the
bottom is folded: apply mode, what to change in the system, `hosts` entries, your own domains and
servers, excluded addresses, a pinned provider, the log folder and import of 1.x settings.

**Automatic checks** are off until you switch them on, and run only while AI-DNS is on. On Windows
the icon runs them: after it starts, every few hours and once after a VPN is turned off. No window
pops up; a notification reports a failure. On Linux a systemd timer runs them.

**Background check** runs while AI-DNS is on: every 15 minutes the service status refreshes
silently (in the tray or a minimized window) and the window and service list pick it up without
notifications. While AI-DNS is off, one check is made for the whole off period. Notifications and
repair on failure still follow the automatic check settings; the "Check" button runs a check at
once.

**Service modes.** A server is chosen only if it opens every **required** service (by itself or
through a separate route). **Preferred** services count when ranking. By default ChatGPT and
Claude are required; GitHub Copilot and Cursor are preferred; Microsoft Copilot and Grok are not
checked until you turn them on.

**Command line** (`ai-dns` in the installed Windows version and on Linux; `ai-dns-cli.exe` in the
portable Windows archive). The installer puts `ai-dns.exe` in its `bin` folder and, when that
option is ticked, adds the folder to the system `PATH` so `ai-dns` works in any console; uninstall
removes the entry. Without a command `ai-dns` prints a short help, `ai-dns --help` lists all
commands and options:

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo-windows-en-dark.gif">
  <img src="docs/demo-windows-en-light.gif" width="640" alt="ai-dns enable, check and disable in Windows Terminal">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo-linux-en-dark.gif">
  <img src="docs/demo-linux-en-light.gif" width="640" alt="ai-dns enable, check and disable on Linux">
</picture>

</div>

| Command | What it does |
|---|---|
| `enable` | Find the best server and turn it on; when AI-DNS is already on and works, change nothing. `--test-only` checks only and writes nothing, `--dry-run` logs what it would change |
| `update` | Download the lists again and switch only if a working server is found |
| `disable` | Revert everything the program changed. `--full` also, after confirmation, resets adapters that point at a smart DNS without a record and deletes commented `hosts` lines |
| `status` | Show the configuration and check every service, `--json` for scripts |
| `report` | Save a support archive: logs, settings and the change record, without computer and user names |

Global options: `--language en|ru`, `--non-interactive`. Exit codes: 0 success, 1 failure,
2 no working server (nothing changed), 3 finished with remarks, 4 another run is in progress,
5 interrupted, 6 cancelled.

### What changes in the system

| What | Windows | Linux |
|---|---|---|
| Route for the services' domains (default) | NRPT rules marked `AIDNS` | `/etc/systemd/resolved.conf.d/ai-dns.conf` with routing domains |
| Adapter DNS (full mode) | primary and fallback server on adapters with a gateway | all DNS through the drop-in or `/etc/resolv.conf` |
| IPv6 (full mode) | switched off where AAAA answers would bypass the proxy | unchanged |
| DNS-over-HTTPS | Windows 11 DoH templates for the chosen servers | unchanged |
| Browser "secure DNS" | Chrome, Chromium, Edge, Brave, Firefox policies | `ai-dns.json` in the Chrome, Chromium, Edge and Brave policy folders |
| `hosts` entries for the services | commented out with `# AIDNS-disabled:` | the same |
| Program data | `%ProgramData%\AI-DNS` | `/var/lib/ai-dns`, settings in `/etc/ai-dns` |

The browser policies switch off the browsers' "secure DNS" for every site, not only for the AI
services. In full mode IPv6 is switched off for the whole adapter. Both are listed in the
confirmation before anything changes.

Everything except the program data can be switched off in the settings. Each change is recorded
before it is made and confirmed after. If a run was interrupted, the next one first reverts the
unfinished part. Rollback reverts a setting only while it still holds the AI-DNS value; if it was
changed after turning on, it is left as is and reported. DNSSEC and DNS-over-TLS on Linux are never
touched, and neither are VPN and virtual adapters.

### How it works

1. **Server lists.** The bundled signed list is merged with the list from this repository (its
   Ed25519 signature is checked) and, if enabled, the shared
   [DnsSwitch](https://github.com/WhIteGh0s1/DnsSwitch) list. Lists are cached for 6 hours; a stale
   cache is used for at most 14 days.
2. **Reference answers.** Each service is resolved through public DNS to tell a proxy from a
   direct answer.
3. **Probing.** All servers are queried in parallel; when port 53 is intercepted, DNS-over-HTTPS
   is used.
4. **Service checks.** Each service is opened at the address the server returned: Cloudflare
   region, API answers, certificates, resets and stalled downloads. Nothing is sent over an
   unverified connection.
5. **Choice and apply.** The best server that opens every required service becomes the primary,
   the next one the fallback. Services the primary does not open get a separate route. After
   applying, every service is checked again through the system DNS.

### zapret, GoodbyeDPI, VPN

When zapret, GoodbyeDPI, ByeDPI, SpoofDPI, Cloudflare WARP or a local DNS proxy is running, AI-DNS
leaves the adapter DNS alone and routes only the services' domains to the smart DNS. If the
zapret host list contains a service domain, the program warns that those connections go through
zapret and bypass the proxy. A connected VPN may route traffic around the smart DNS, which is
reported too.

### Moving from 1.x

Install 2.0 over it. The window shows that AI-DNS 1.x is on: the first "Turn on" or "Turn off"
takes the 1.x changes into the program's own record, and "Turn off" reverts them as well. 1.x
settings can be imported in "Advanced" → "Settings of AI-DNS 1.x". The old 1.x folder can then be
deleted.

### FAQ

**The browser says "Managed by your organization".** That comes from the policy that switches the
browser's built-in "secure DNS" off; without it the browser would bypass the system DNS. The note
disappears after AI-DNS is turned off. The policy is optional: "Advanced" → "What AI-DNS may change".

**Can my account be blocked?** The terms of ChatGPT, Claude, Gemini and other services limit the
countries they may be used from, and an account can be restricted. Check the terms of a service
before using it. AI-DNS is not meant for reaching resources blocked by law, and such resources are
not added to its list.

**Gemini opens but says it is not available in your region yet (1060).** The Gemini site checks
the region itself after sign-in: this cannot be checked from outside, and a DNS change cannot fix
it. Gemini is therefore marked as "probably works" rather than "works".

**A service still does not open after turning on.** Reload the page. If that does not help, restart
the browser completely, including its background processes, and then press "Find again".

**Windows shows a SmartScreen warning.** The files are not code-signed yet. Check them with
`SHA256SUMS.txt` and `gh attestation verify`.

**How do I remove it completely?** Press "Turn off", then uninstall the program in Windows "Apps"
or with your package manager. Uninstalling turns AI-DNS off by itself (on Windows it stops if that fails; on Linux the package is removed, and the change record and a copy of `ai-dns` stay in `/var/lib/ai-dns` to finish with `sudo /var/lib/ai-dns/ai-dns disable`), removes the icon,
autostart, the check timer and the `PATH` entry, and asks whether to keep settings and logs (by
default they stay). An "Uninstall AI-DNS" shortcut is also in the install folder.

### Thanks

The idea of a Linux version first appeared in the [Zortran/ai-dns](https://github.com/Zortran/ai-dns)
fork, thanks to its author. The Linux version in AI-DNS 2.0 is written from scratch, building on the
experience of that fork.

### Changelog

All changes by version are in [CHANGELOG.md](CHANGELOG.md).

### Privacy and security

The program sends nothing to the author: see [PRIVACY.md](PRIVACY.md). Report vulnerabilities as
described in [SECURITY.md](SECURITY.md); how to help is in [CONTRIBUTING.md](CONTRIBUTING.md).

### Build from source

Requires stable Rust. `cargo build --release -p ai-dns` builds `AI-DNS` and `ai-dns-cli`,
`cargo test --workspace` runs the tests, and `cargo run -p xtask -- dist` builds the release files
(on Windows it needs [Inno Setup 6](https://jrsoftware.org/isinfo.php)). On Linux the window needs
`libxkbcommon-dev` and `libwayland-dev`. The Windows ARM64 build needs clang from LLVM (for
`ring`).

---

## License / Лицензия

- Код / Code: [Apache License 2.0](LICENSE)
- Сторонние компоненты / Third-party components: их лицензии в файле `THIRD-PARTY-NOTICES.txt` рядом с программой и в настройках ("Лицензии сторонних компонентов") / their licenses are in `THIRD-PARTY-NOTICES.txt` next to the program and in the settings ("Third-party licenses")

---

<div align="center">
<sub>Copyright © 2026 Lev Burmistrov (Mahiron-hq)</sub>
<br>
<sub>Mahiron.HQ@protonmail.com | <a href="https://t.me/mahiron_hq">t.me/mahiron_hq</a></sub>
</div>
