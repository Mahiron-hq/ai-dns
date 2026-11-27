# Участие / Contributing

## Русский

Спасибо, что хотите помочь. Больше всего пользы приносят:

- **Сообщения об ошибках.** Откройте issue по шаблону и приложите архив для поддержки: в окне
  «Настройки» → «Сохранить архив для поддержки» или `ai-dns-cli report`. Имя компьютера и
  пользователя в нём заменены.
- **Новые и умершие провайдеры.** Напишите в issue по шаблону «Провайдер»: адреса, адрес DoH,
  сайт. Список в `catalog/providers.json` подписывается, поэтому меняет его только автор.
- **Переводы и тексты.** Все строки лежат в `crates/core/src/text/ru.rs` и `en.rs`; ключи в обоих
  файлах должны совпадать, это проверяет тест.

### Код

- Rust stable, `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` и
  `cargo test --workspace` должны проходить без замечаний.
- Логика живёт в `crates/core` и не трогает систему напрямую: всё идёт через `Platform` и
  `Network`, у которых есть подделки для тестов. Новая логика приходит с тестами; покрытие
  `crates/core` держится около 100% строк.
- Любое изменение системы сначала записывается в `ledger.json`, и у него есть откат.
- Комментарии на английском и только там, где без них непонятно. Длинное тире (U+2014) не
  используется нигде.

Pull request лучше начать с issue, чтобы обсудить идею до работы.

## English

Thank you for wanting to help. The most useful contributions are:

- **Bug reports.** Open an issue from the template and attach the support archive: "Settings" →
  "Save an archive for support" in the window, or `ai-dns-cli report`. Computer and user names are
  replaced in it.
- **New and dead providers.** Use the "Provider" issue template: addresses, DoH address, website.
  `catalog/providers.json` is signed, so only the author changes it.
- **Translations and texts.** All strings are in `crates/core/src/text/en.rs` and `ru.rs`; both files
  must have the same keys, which a test checks.

### Code

- Stable Rust; `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` must pass cleanly.
- Logic lives in `crates/core` and never touches the system directly: everything goes through
  `Platform` and `Network`, which have fakes for tests. New logic comes with tests; line coverage of
  `crates/core` is kept near 100%.
- Every system change is recorded in `ledger.json` first and has a rollback.
- Comments are in English and only where the code is not clear without them. The em dash (U+2014)
  is not used anywhere.

Please start a pull request with an issue, so the idea can be discussed before the work.
