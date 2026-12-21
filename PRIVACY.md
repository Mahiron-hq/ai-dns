# Конфиденциальность / Privacy

## Русский

AI-DNS ничего не отправляет автору и не собирает статистику. Программа обращается в сеть только для
своей работы:

| Куда | Зачем |
|---|---|
| Серверы smart DNS из списка и ваши собственные | DNS-запросы к доменам проверяемых сервисов и к `ya.ru` (жив ли сервер) |
| Публичные DNS Яндекса, Google и Cloudflare (обычные и DNS-over-HTTPS) | эталонные ответы, чтобы отличать прокси от прямого ответа |
| Сайты и API проверяемых сервисов (ChatGPT, Claude, Gemini и включённые вами) | открытие страницы и запрос к API с заведомо недействительным ключом, чтобы узнать регион; ваши ключи и аккаунты не используются |
| `raw.githubusercontent.com`, `cdn.jsdelivr.net` | списки провайдеров (этот репозиторий и, если включено, DnsSwitch) |
| `api.github.com` | проверка новой версии, если она включена в настройках |
| `TEST-NET` 192.0.2.1 и 198.51.100.1 | проверка, не перехватывает ли кто-то порт 53; эти адреса никому не принадлежат |

Выбранный smart DNS видит домены сервисов, которые через него идут. В бережном режиме (по
умолчанию) это только домены проверяемых сервисов.

Чтобы браузеры не ходили в обход системного DNS, политики выключают их собственный «безопасный
DNS» (DNS-over-HTTPS) для всех сайтов: запросы браузера к остальным сайтам идут к вашему обычному
DNS, а не к DoH-серверу браузера. В полном режиме IPv6 выключается на адаптере целиком. Оба пункта
видны в окне подтверждения и отключаются в настройках.

На компьютере хранятся настройки, запись изменений (`ledger.json`), кэш списков и логи:
`%ProgramData%\AI-DNS` в Windows, `/var/lib/ai-dns` и `/etc/ai-dns` в Linux. Логи содержат
адреса серверов, имена адаптеров и результаты проверок. Архив для поддержки создаётся только по
вашей команде, имя компьютера и пользователя в нём заменяются, и никуда сам не отправляется.

## English

AI-DNS sends nothing to the author and collects no statistics. It goes online only to do its job:

| Where | Why |
|---|---|
| Smart DNS servers from the list and your own | DNS queries for the checked services' domains and for `ya.ru` (is the server alive) |
| Public DNS of Yandex, Google and Cloudflare (plain and DNS-over-HTTPS) | reference answers, to tell a proxy from a direct answer |
| Websites and APIs of the checked services (ChatGPT, Claude, Gemini and the ones you turn on) | opening the page and an API request with a deliberately invalid key to learn the region; your keys and accounts are never used |
| `raw.githubusercontent.com`, `cdn.jsdelivr.net` | provider lists (this repository and, if enabled, DnsSwitch) |
| `api.github.com` | the new version check, when it is on in the settings |
| `TEST-NET` 192.0.2.1 and 198.51.100.1 | checking whether port 53 is intercepted; nobody owns these addresses |

The chosen smart DNS sees the domains of the services routed through it. In split mode (the
default) these are only the checked services' domains.

So that browsers do not bypass the system DNS, the policies switch off their own "secure DNS"
(DNS-over-HTTPS) for every site: the browser's lookups for all other sites go to your usual DNS
instead of the browser's DoH server. In full mode IPv6 is switched off for the whole adapter. Both
are shown in the confirmation and can be switched off in the settings.

The computer keeps the settings, the change record (`ledger.json`), the list cache and logs:
`%ProgramData%\AI-DNS` on Windows, `/var/lib/ai-dns` and `/etc/ai-dns` on Linux. Logs contain server
addresses, adapter names and check results. The support archive is made only when you ask for it,
has the computer and user names replaced, and is never sent anywhere by the program.
