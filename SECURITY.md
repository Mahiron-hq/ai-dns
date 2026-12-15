# Безопасность / Security

## Русский

### Поддерживаемые версии

Исправления безопасности выходят для последней версии 2.x. Версия 1.x получает только обновления
списка провайдеров до мая 2027 года.

### Как сообщить об уязвимости

Не открывайте публичный issue. Используйте
[закрытое сообщение об уязвимости](https://github.com/Mahiron-hq/ai-dns/security/advisories/new) на
GitHub или напишите на Mahiron.HQ@protonmail.com. Опишите версию, систему, шаги воспроизведения и
что можно сделать с помощью уязвимости. Ответ – в течение 7 дней, исправление – как можно скорее,
с упоминанием автора сообщения, если он не против.

### Что считается уязвимостью

- Изменение или откат настроек, которые AI-DNS не записывал как свои.
- Выполнение кода или запись файлов от имени администратора через данные программы, настройки,
  списки провайдеров или ответы сети.
- Приём неподписанного или подменённого списка провайдеров.
- Отправка данных по соединению с непроверенным сертификатом.
- Утечка личных данных в логах или архиве для поддержки.

Smart DNS по своей природе видит домены, которые через него идут, и может подменить ответ: это
известное свойство, а не уязвимость AI-DNS.

### Как проверить файлы релиза

Каждый файл есть в `SHA256SUMS.txt`, а сборка подписана GitHub:
`gh attestation verify <файл> -R Mahiron-hq/ai-dns`.

## English

### Supported versions

Security fixes are released for the latest 2.x version. Version 1.x receives only provider list
updates until May 2027.

### Reporting a vulnerability

Do not open a public issue. Use
[private vulnerability reporting](https://github.com/Mahiron-hq/ai-dns/security/advisories/new) on
GitHub or write to Mahiron.HQ@protonmail.com. Include the version, the system, steps to reproduce
and what the vulnerability allows. You will get an answer within 7 days and a fix as soon as
possible, with credit if you want it.

### What counts as a vulnerability

- Changing or rolling back settings that AI-DNS did not record as its own.
- Running code or writing files as administrator through the program data, settings, provider
  lists or network answers.
- Accepting an unsigned or tampered provider list.
- Sending data over a connection with an unverified certificate.
- Personal data leaking into logs or the support archive.

A smart DNS by its nature sees the domains routed through it and can forge answers: this is a known
property, not a vulnerability in AI-DNS.

### Verifying release files

Every file is listed in `SHA256SUMS.txt`, and the build is attested by GitHub:
`gh attestation verify <file> -R Mahiron-hq/ai-dns`.
