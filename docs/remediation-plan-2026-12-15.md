# План исправлений по ревью 2026-12-15 — zeshicast

Источники находок:

* `review/README.md` (локальный файл, в репозиторий не входит) — ревью v0.4.0 (четыре прохода: UX-интерактив, визуал,
  GTK-рантайм, ядро) + скриншоты обеих тем в `review/shots*/`. Ссылки ниже: **T#** — топ-15,
  **UX** — раздел 1, **V#** — раздел 2, **G#** — раздел 3, **C#** — раздел 4.
* `deslop_plan.md` (прогон `deslop-please v0.2.0`, лежит в
  `~/.gemini/antigravity-cli/brain/93cedf4b-…/deslop_plan.md`). Ссылки: **D1.1–D3**.
  Цифры перепроверены на `df3c454`: `module-cycle` 2, `wide-directory` 3, `time-in-test` 25 — совпадают.

Ревизия на старте: `df3c454` (v0.4.0 + иконки в строках + nix sqlite).

Как пользоваться: фазы упорядочены по риску; внутри фазы шаги независимы, если не сказано иное.
Каждый шаг — «находка → правка → тест → критерий приёмки», оценка **S** (≤ 1 ч), **M** (полдня),
**L** (день+). Статус: ✅ done · 🟡 partial · 🔜 open · ⏸ ждёт решения владельца (см. «Решения»).

---

## Сводка

| Фаза | Тема | Шагов | Объём | Зачем первой/здесь |
|---|---|---:|---|---|
| R0 | Подготовка: базовая линия, скрипты проверки | 3 | S | чтобы каждую фазу мерить «до/после» |
| R1 | Данные и безопасность | 11 | M | потеря данных, утечки, паники, инъекция |
| R2 | Клавиатура и навигация | 14 | L | ядро опыта лаунчера; T#3, T#4 ломают доверие |
| R3 | Обратная связь, ошибки, тексты, a11y | 8 | M | «всё зелёное» скрывает отказы |
| R4 | Главный поток и производительность | 9 | L | фризы, 35–40 пробуждений/с в простое |
| R5 | Процессы, шаблоны, жизненный цикл | 6 | L | закрывает классы проблем, а не экземпляры |
| R6 | Визуал: контраст и тема | 7 | M | светлая тема сломана, белое на акценте |
| R7 | Визуал: сетка, плотность, компоненты | 12 | L | ✅ сделано сейчас (D5) |
| R8 | Архитектура (deslop) и UI-слой | 6 | L | циклы модулей, широкие директории, time-in-test |
| R9 | Тесты и защита от регрессий | 5 | M | инварианты на диске, визуальный харнесс, CI |

**Принцип порядка.** Сначала то, что теряет данные или исполняет чужой код (R1), затем
поведение, которое пользователь видит каждый вызов (R2–R3), затем структурные причины (R4–R5).
Визуал (R6–R7) — после, чтобы не перекрашивать то, что ещё переделывается. Механические переносы
файлов (R8.3) — **последними и отдельными коммитами без логики**, иначе все предыдущие фазы будут
конфликтовать на каждом rebase.

**Пересечения ревью и deslop** — чинить вместе, одним изменением:

| deslop | Ревью | Общий шаг |
|---|---|---|
| D1.2 цикл `app::preferences ↔ app::clipboard` | G1/T#1 retention на каждый символ | R1.1 |
| D1.1 #4 `config → services::db_key` (экспорт) | C5 `--export --include-secrets` | R1.9 (логика) → R8.1 (перенос) |
| D1.1 #3 `services::terminal → action::ProcessCommand` | C11 «Run in Terminal» через `bash -c` | R5.3 |
| D1.1 #6 `placeholders → search::calculator` | C2/T#6 шаблоны и `$( )` | R5.2 |
| D1.1 #5 `action → search::web::execute_http_request` | — | R8.1 |
| D3 группа B (TTL/debounce на `Instant`) | G8 нет generation-токенов, C17 кэши | R4.8 + R8.4 |

**Слепое пятно deslop.** `src/ui` объявлен под `#[cfg(feature = "gui")]` (`src/lib.rs:17`), и
линтер его не анализирует. А это 23 элемента в `src/ui/` (>15, `wide-directory`), 16 в
`src/ui/views/` и `build_ui` на ~1290 строк. Со `ui/` в подсчёте `src/` станет 20 элементов, а не
19. Учтено в R8.3/R8.5.

---

## Как проверять (полный набор, как CI)

```sh
cargo fmt --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
nix develop --command cargo clippy --all-targets --features gui,layer-shell -- -D warnings
nix develop --command cargo test --features gui,layer-shell
deslop-please                      # после R0.2; цель — не расти, после R8 — 0
scripts/visual-check.sh            # после R0.1; скриншоты обеих тем + проверка CSS
```

Живые замеры латентности — по `docs/development.md` («Measured Performance»), с проверкой на
зависшие Wayland-клиенты перед `wtype` (см. инцидент 2026-11-02).

---

## R0. Подготовка

### R0.1 — ✅ Скрипт визуальной проверки (S)
* **Правка:** перенести харнесс ревью (nested headless sway + grim, свой D-Bus, temp HOME, короткий
  `XDG_RUNTIME_DIR`) в `scripts/visual-check.sh [dark|light] <out-dir>`, с засевом данных
  (clipboard, сниппеты, уведомления — как в `shots2-*`). Добавить `scripts/contrast-check.py`
  (замер `px.py` из ревью): контраст токенов текста на фонах в обеих темах.
* **Приёмка:** одна команда даёт те же 18 кадров, что `review/shots2-{dark,light}/`, и
  `grep -c "Theme parser error"` по логу демона = 0.

### R0.2 — ✅ Базовая линия deslop (S)
* **Правка:** `deslop-please --update-allow .deslop-please.allow` на текущем долге (30 ошибок),
  чтобы проверку можно было включить сразу (⏸ D6) и сжигать долг по фазам.
* **Приёмка:** `deslop-please` зелёный на `master`; новый цикл или широкая директория валят прогон.

### R0.3 — ✅ Поправить устаревшие утверждения (S)
* **Правка:** в шапку `docs/ui-ux-review-2026-10-05.md` добавить пометку: пункты «кнопки
  достижимы по Tab», «network toasts», «все задокументированные шорткаты подключены» не подтвердились
  (ссылка на `review/README.md`, раздел 1).

---

## R1. Данные и безопасность

### R1.1 — ✅ Retention не режет историю на полуслове + цикл preferences↔clipboard (G1, T#1, D1.2) — M
* **Сейчас:** каждое `changed` в поле настроек → `set_preference` → для `clipboard_retention`
  сразу `enforce_clipboard_retention()` (`src/ui/launcher/build.rs:1154`,
  `src/app/preferences.rs:251`). Набор «100 → 500» проходит через «5» и режет историю и кэш PNG.
* **Правка:**
  1. UI: текстовые и числовые преференсы коммитятся на `activate` и focus-out (плюс debounce
     ~600 мс как страховка); `changed` только помечает поле «грязным».
  2. `app::preferences::set_preference` только валидирует и пишет, возвращает
     `PreferenceEffect { prune_clipboard, notification_bodies, … }`; побочные эффекты исполняет
     оркестратор в `app/mod.rs`. Это и разрывает цикл D1.2.
  3. Уменьшение лимита ниже текущего числа записей — через подтверждение («Удалить 412 старых
     записей?»); нечисловое значение отклоняется с сообщением.
* **Тесты:** `set_preference_does_not_prune` (unit, app); `lowering_retention_prunes_only_on_commit`;
  `a_non_numeric_retention_is_rejected`.
* **Приёмка:** в живой сессии набор «500» в поле при 100 записях не удаляет ни одной;
  `deslop-please` больше не видит цикл в `zeshicast::app`.

### R1.2 — ✅ Приложения переживают перезапуск демона: стоп-гап (C1, T#2) — S
* **Правка:** `KillMode=process` в `packaging/zeshicast-gtk.service` и в `serviceConfig` в
  `flake.nix:200` (оба юнита). Комментарий: почему так и что R5.1 заменит это на отдельные scope.
* **Приёмка (ручная):** запустить Firefox из палитры → `systemctl --user restart zeshicast` →
  Firefox жив. Демон после рестарта не наследует осиротевших детей в `systemctl status`.

### R1.3 — ✅ Невалидный strftime не роняет поиск (C4) — S
* **Правка:** `format_local_time` (`src/placeholders.rs:535`) — предварительный разбор через
  `StrftimeItems`, при `Item::Error` вернуть литерал шаблона (или `⟨bad date format⟩`); либо
  `write!` в `String` с обработкой `Err`. Линт расширений (`extension_lint.rs`) и загрузка
  сниппетов/команд предупреждают о плохом формате.
* **Тест:** `an_invalid_date_format_does_not_panic` (`{{date:%d.%m %H:%i}}`).
* **Приёмка:** сниппет с таким шаблоном не мешает открытию палитры.

### R1.4 — ✅ `open_url` не открывает локальное (C6, T#15) — S
* **Правка:** `json_url_requires_capability` (`src/search/commands.rs:884`) → разбор URL
  (`url` уже в дереве зависимостей через `ureq`): `open_url` разрешает только `http`, `https`,
  `mailto`; `file:`, голый путь и прочие схемы требуют `open_path` или отклоняются.
* **Тесты:** `file:/etc/passwd`, `/home/u/x.desktop`, `FILE:///x`, `foo://bar` → denied без
  `open_path`; `https://…` → ok. Существующий
  `a_reply_cannot_reach_the_filesystem_through_a_file_url` расширить этими случаями.

### R1.5 — ✅ `wtype --` для текста (C, низкое) — S
* **Правка:** `src/services/text_input.rs:8` — `exec wtype -- "$@"` на текстовом пути.
* **Тест:** скрипт-строка содержит `--`; ручная проверка `- bullet`.

### R1.6 — ✅ Экранирование внутри `$( … )` и обратных кавычек: срочная заплатка (C2, T#6) — M
* **Сейчас:** `scan_shell` (`src/placeholders.rs:215-320`) не знает о подстановке команд, внутри
  `"$(… {{x}} …)"` контекст считается `Double`, а фактически он снова неквотированный. `<<` внутри
  `"…"`/`$((…))` ошибочно считается heredoc.
* **Правка (заплатка до R5.2):** отслеживать стек `$(`/`` ` ``/`$((`; внутри `$(` значение
  экранировать как в неквотированном контексте (одинарные кавычки); внутри обратных кавычек
  плейсхолдер не раскрывать (как уже сделано для комментариев) и писать предупреждение в лог;
  `<<` считать heredoc только в неквотированном контексте вне `$((`.
* **Тесты (с `sh -c` и маркер-файлом, как P1/P2 прошлого плана):**
  `"$(date -d {{c}})"`, `"$(echo '{{c}}')"`, `` `basename {{c}}` ``, `"a<<b {{c}}"`,
  `$((1<<2)) {{c}}` со значением `x; touch MARK` и `'$(touch MARK)'` → маркер не создаётся.
* **Приёмка:** раздел «Placeholder Handling» в `docs/security.md` снова соответствует коду.

### R1.7 — ✅ Текст буфера обмена не попадает в `usage` (C3, T#14) — M
* **Правка:** для `Clipboard`/`Snippet`/`Calculator` identity — HMAC от значения ключом БД (есть
  `services::crypto`), без ключа — константа на категорию. Удаление/очистка clipboard удаляет
  соответствующие строки `usage`; приватный режим не пишет usage для clipboard; лимит таблицы
  (например, 5000 строк, LRU).
* **Миграция:** schema +1 — удалить существующие строки `usage` с identity `clipboard:%`.
* **Тест (на файле БД, не в памяти):** после paste из истории `sqlite3 zeshicast.db` не содержит
  подстроки скопированного текста; после Clear history строк нет.

### R1.8 — ✅ `files_exclude` чистит и БД (C10) — S
* **Правка:** `from_rows` (`src/search/file_index.rs:132-153`) возвращает отфильтрованные пути,
  `load_or_build` удаляет их из `files`.
* **Тест:** существующий `a_newly_excluded_folder_leaves_the_stored_index` дополнить проверкой
  таблицы. **Приёмка:** `docs/privacy.md:107` верен.

### R1.9 — ✅ Экспорт с секретами (C5; логика, перенос — R8.1) — M
* **Правка:** фильтр истории применяется на обоих путях; `stage_database_key` на обоих (ключ из
  keyring попадает в архив только с `--include-secrets`); архив создаётся с `0600`; БД снимается
  через `VACUUM INTO` (или backup API) вместо `fs::copy` живого файла; staging-директория — только
  санитизированный `preferences.toml`; `.zeshicast-backup-*` хранить последние N=3.
* **Тесты:** архив без `--include-history` не содержит `clipboard`/`usage`; права файла `0600`;
  импорт архива с ключом из keyring расшифровывает историю.

### R1.10 — ✅ Legacy-файлы не воскресают, удалённое не живёт в памяти (C12, C низкое) — S
* **Правка:** маркер `meta.legacy_migrated` вместо «таблица пуста» (`src/app/mod.rs:91-124`);
  после успешной миграции переименовать `clipboard.txt`/`snippets.txt` в `*.migrated` (и сказать
  владельцу про его `~/.config/zeshicast/clipboard.txt` 0644). `reload_snippets` очищает
  `self.snippets`, когда данных нет.
* **Тесты:** Clear history → рестарт → история пуста; удалить последний сниппет → не ищется.

### R1.11 — ✅ Недоступный keyring ≠ потерянный ключ (C7, C8) — M
* **Правка:** при `key_store = secret-service` и недоступном сервисе — `Unavailable`, а не
  `Lost`; ленивый повтор (по таймеру с бэкоффом и при первом показе палитры), затем догрузка
  истории. Пока `storage_error` установлен — никакого pruning картинок и строк.
* **Тесты:** `an_unreachable_secret_service_is_unavailable_not_lost`;
  `image_cache_is_not_pruned_while_history_is_locked`.

---

## R2. Клавиатура и навигация

### R2.1 — ✅ Enter не запускает устаревшую строку (T#3) — M
* **Правка:** `generation.begin()` в `request_off_thread` до постановки debounce
  (`src/ui/search_flow.rs:241-265`); список хранит запрос, под который отрисован; Enter
  (`src/ui/keybindings.rs:125-152`): если `entry.text()` ≠ отрисованному — флаг pending-Enter,
  который выполнит `deliver` для актуального запроса (таймаут 300 мс → синхронный поиск).
* **Тест:** вынести решение «что делать на Enter» в чистую функцию
  `(rendered_query, entry_text, pending) → Run | Defer` и покрыть юнит-тестами; плюс тест
  `SearchFlow`: устаревший `deliver` после нового нажатия отбрасывается.
* **Приёмка (живая):** `fire⏎` набранное за < 100 мс запускает Firefox 20/20 раз.

### R2.2 — ✅ Enter на сфокусированной кнопке нажимает кнопку (T#4) — S
* **Правка:** в ветках Return (`keybindings.rs:126`, `338-427`) — `Proceed`, если фокус окна на
  `Button`/`Switch`/`DropDown`/`CheckButton`/`Scale` (вообще — не entry и не список текущего view).
* **Приёмка:** Tab → «Pin»/«Disconnect»/«Suspend»/«Clear all» + Enter активирует именно кнопку.

### R2.3 — ✅ Esc из вложенного view (UX) — S
* **Правка:** `keybindings.rs:329-333` — убрать ручные `set_visible`/`grab_focus`; видимость
  поиска/футера — только в view-changed callback (`build.rs:253-264`); фокус в entry только при
  возврате в Root, иначе восстановить фокус view (запоминать при push).
* **Приёмка:** Ctrl+D → Network → Esc: Dashboard без поля поиска, фокус на карточке Network.

### R2.4 — ✅ «Edit Snippet» редактирует, а не дублирует (UX) — S
* **Правка:** нести `snippet_id` и `prefix` в действии; `action_panel_controller.rs:241-247`
  передаёт `Some(id)`, заголовок «Edit snippet».
* **Тест:** правка через панель не меняет число сниппетов.

### R2.5 — ✅ Детали расширения по Enter (UX) — S
* **Правка:** `keybindings.rs:364-367` вызывает ту же логику, что `row_activated`
  (`build.rs:1134-1143`).

### R2.6 — ✅ Набор текста возвращает фокус в поиск (UX) — S
* **Правка:** в root, если клавиша печатная и entry не в фокусе —
  `grab_focus_without_selecting()` и переслать символ (через `entry.insert_text` с позицией).
* **Приёмка:** клик по строке → набор `abc` попадает в поиск.

### R2.7 — ✅ Панель действий ведёт себя как лаунчер (UX) — S
* **Правка:** «Run», «Open containing folder», «Run in terminal» вызывают `finish_interaction`;
  Ctrl+K в Actions закрывает панель; подписи шорткатов справа (совместно с R7.5); проверка
  категории `"App"` вместо `"Application"` (`src/app/launch.rs:128`).

### R2.8 — 🔜 Clipboard и Snippets: Enter как в root (UX, ⏸ D3) — M
* **Правка:** оба view через `paste_clipboard_row`/`enter_pastes` с учётом
  `clipboard_enter_action`; Ctrl+Enter — копировать; в clipboard view — текстовый фильтр
  (тот же `SearchFlow`, debounce) рядом с dropdown типа; «New snippet» — первая строка в Snippets.
* **Приёмка:** Ctrl+H → выбрать → Enter: текст вставлен в предыдущее окно, лаунчер закрыт.

### R2.9 — ✅ Emoji с клавиатуры (UX) — M
* **Правка:** Enter в поиске — первый результат; стрелки — навигация по FlowBox (focus
  в сетку по ↓ из поиска); категории — не в Tab-цепочке (или Alt+1…9); выбор следует правилу
  paste-or-copy и закрывает лаунчер; подтверждение — общий тост.

### R2.10 — ✅ Audio inputs и тумблеры Dashboard (UX) — M
* **Правка:** Up/Down двигают список, в котором фокус (`keybindings.rs:453-455`); Tab между
  списками выходов/входов; Dashboard — двумерная навигация стрелками по карточкам и чипам,
  Enter/Space переключают (после R2.2 это не конфликтует).

### R2.11 — ✅ Панели и формы (UX) — M
* **Правка:** capture-phase Return или `connect_activate` во всех entry панелей (сниппет, alias,
  form); инлайн-строка ошибки вместо тихого no-op; контент сниппета — `TextView` (Ctrl+Enter —
  сохранить); в form panel — кнопка Cancel, проверка required, Bool без двойной подписи
  (`forms.rs:39,109`); alias panel — префилл текущего alias и «Remove alias».

### R2.12 — ✅ Выделение переживает изменение списка (UX) — S
* **Правка:** после Pin/Delete/Dismiss — выбор по identity, иначе тот же индекс с клампом
  (`results.rs:161`, `views/clipboard_history.rs:170`, `views/snippets.rs:36`,
  `views/notifications.rs:123-131`); clipboard Delete обновляет список после ответа
  подтверждения, а не до (`keybindings.rs:577-579`); счётчик футера обновляется.

### R2.13 — ✅ PageUp/PageDown/Home/End в списках (UX) — S
* **Правка:** `src/ui/widgets.rs:68-88` — постраничный переход, Home/End при пустом поиске
  (иначе — в entry); wrap-around не включать (по умолчанию в Raycast его нет).

### R2.14 — ✅ Декларативная таблица клавиш (UX, «топ-3 улучшения») — L
* **Правка:** одна таблица `(view, key, modifiers, label, handler)`, из которой строятся:
  обработчик клавиш, подсказки в футере для каждого view (футер становится видимым и в
  sub-view, с контекстными действиями), подписи в панели действий и шпаргалка в Preferences
  (`preferences.rs:434-451`, сейчас врёт про Tab и Esc). Глобальные шорткаты (Ctrl+O, …) — из
  любого view. Добавить Backspace-на-пустом = назад; Esc с непустым запросом сначала очищает.
* **Тест:** тест-инвариант «каждая запись таблицы имеет обработчик, каждый обработчик есть в
  таблице»; шпаргалка генерируется, а не пишется руками.
* **Зависит от:** R2.1–R2.13 (сначала поведение, потом его единое описание).

---

## R3. Обратная связь, ошибки, тексты, доступность

### R3.1 — ✅ Единый канал результата (T#5, V16) — M
* **Правка:** `execute`/`copy_value`/сохранения возвращают
  `Outcome::{Ok(msg), Failed(reason), Denied(reason)}`; `show_toast_osd(kind, text)` с тремя
  стилями (нейтральный по умолчанию, success, error — `.osd-toast.error` на `@ac_red`), `ellipsize`
  + `max_width_chars(48)`, длительность от длины (1.2 с + 50 мс/символ, максимум 5 с). Для
  pin/delete/dismiss — «Undo» в тосте (Ctrl+Z, 5 с).
* **Приёмка:** «✓ Copied» не показывается при неудаче копирования (`run.rs:579-582`).

### R3.2 — ✅ Все тихие ошибки — в канал (T#5) — M
* **Правка:** перевести на `Outcome` все места из раздела 1 ревью: spawn (`action.rs:1603,1612`),
  отказ гейта (`run.rs:389,411`), форма (`run.rs:121-123`), вторичные действия (`run.rs:481,495,602`),
  pin (`keybindings.rs:249`), alias/snippet (`panels.rs:162,270`, `keybindings.rs:600`),
  dashboard/network `let _ =` (`run.rs:430,442`). Отказ ошибки, случившийся после скрытия окна,
  показывается тостом без окна.
* **Тест:** `grep -n 'eprintln!' src/ui` → только startup/CLI-пути (тест-скрипт в R9).

### R3.3 — ✅ Преференсы: откат и причина (T#5) — S
* **Правка:** ошибка записи `preferences.toml` (`build.rs:1156-1158`) возвращает контрол в
  прежнее состояние и показывает error-тост с путём и причиной.

### R3.4 — ✅ Сеть: состояние и подтверждение (UX) — M
* **Правка:** Enter на Wi-Fi → строка в состоянии «Connecting…», результат — тост; для
  защищённой сети без профиля — панель с паролем (form panel, поле `password`); пароль — через
  NetworkManager D-Bus (`AddAndActivateConnection` с secrets) или `nmcli … passwd-file` из
  временного файла `0600`, но не аргументом командной строки (виден в `/proc/*/cmdline`) и не в
  логах; Enter на
  активной сети — подтверждение «Disconnect from X?»; решение не по CSS-классу, а по модели.

### R3.5 — ✅ Скрипты: код выхода и токен запуска (UX, G8) — S
* **Правка:** per-run token; результат применяется, только если текущий ScriptOutput view —
  этого запуска; ненулевой код/stderr → view с кодом и stderr, а не тихое закрытие.

### R3.6 — ✅ Тексты: один регистр, глаголы, без отладки (UX) — S
* **Правка:** sentence case везде («Set alias», «Edit snippet», «Copy value», «Clear all»,
  «Window grid», «Search web for …»); подтверждения — заголовок-вопрос + кнопка-глагол
  («Kill process», «Delete», «Suspend»; `src/action.rs:837-845`); убрать `{:?}` («Applied:
  LeftHalf» → «Left half»); «Running JSON command…» → «Running {title}…»; «DND» → «Do not disturb»;
  «Super+Space» в шпаргалке — из конфигурации или «your launcher shortcut».
* **Тест:** тест-линтер строк — нет Title Case в `label`/`title` литералах UI (список исключений).

### R3.7 — ✅ Уведомления по спецификации (G4, G15, V15) — M
* **Правка:** `CloseNotification` прячет тост только при совпадении id и владельца;
  `NotificationClosed` с причинами 1/2/3 из всех путей закрытия; неизвестный id — без сигнала;
  `transient` не сохранять; `critical` проходит DND и имеет отдельный стиль (полоса `@ac_red`) в
  тосте и истории; несколько подряд — стек (до 3) или счётчик «+2»; неизвестный `replaces_id` —
  новый id; hover/leave не закрывает `timeout 0`.
* **Тест:** юнит-тесты на модель сервера; ручной `notify-send --wait` возвращается при dismiss.

### R3.8 — ✅ Доступность (UX) — M
* **Правка:** `update_property(Label)`/`update_relation` для иконочных кнопок футера, «×»,
  карточек Dashboard; фокус карточек — настоящий фокус, а не только `card-selected`; активная сеть,
  активная модель и категория — текстовый маркер, не только цвет.
* **Приёмка:** Orca/`accerciser` (ручная проверка) читает названия всех кнопок футера.

---

## R4. Главный поток и производительность

### R4.1 — ✅ Один хелпер worker→UI (G, здоровье кода) — M
* **Правка:** `ui::spawn_blocking_then(work, on_ui)` на `glib::MainContext::spawn_local` + async
  channel (или `gio::spawn_blocking`); заменить ~10 копий «mpsc + polling `timeout_add_local`»;
  встроенный generation-токен для отбрасывания устаревших результатов.
* **Приёмка:** `grep timeout_add_local src/ui` — только анимации и реальные таймеры.

### R4.2 — ✅ Storage-поток с одним соединением (G3, C16) — L (тесты storage-воркера и flush при выходе; замер `strace` по главному TID отложен: нужна живая сессия)
* **Правка:** долгоживущее соединение на выделенном потоке, команды через канал; pragma/chmod/
  проверка схемы — один раз при открытии; `PRAGMA synchronous=NORMAL` в WAL; кэш состояния ключа
  (включая «недоступен», с TTL); `migrate` в `BEGIN IMMEDIATE` с повторным чтением `user_version`;
  индексатор пишет батчами с короткими транзакциями; сортировка clipboard с tie-break по `rowid`;
  битая строка истории пропускается с предупреждением, а не роняет загрузку.
* **Приёмка:** Notify/копирование/`record_recent` не делают I/O на главном потоке (проверка
  `strace -f -e trace=openat,fsync` по главному TID при копировании — 0 вызовов).

### R4.3 — ✅ Views рисуются из кэша, мутации — в worker (G2) — M (первый кадр из `poll_cache` покрыт тестом; замер 16 мс и `SIGSTOP` WirePlumber отложены: нужна живая сессия)
* **Правка:** Dashboard/Network/Audio первая отрисовка — из `poll_cache`, обновление —
  асинхронно (`launcher_views.rs:48-126`); `--volume`/`--mic-mute` и кнопки mute — в worker с
  `run_capped`, OSD показывает целевое значение сразу и корректирует по ответу; чтение
  preferences в `change_volume` — из кэша.
* **Приёмка:** открытие Dashboard < 16 мс на главном потоке (trace из `trace.rs`); нажатие
  громкости не блокирует цикл при `SIGSTOP` на WirePlumber.

### R4.4 — ✅ Асинхронный D-Bus (G9) — S
* **Правка:** media (`services/media.rs:364-391`) и brightness (`services/brightness.rs:123-136`) —
  `call_future`/`call` с колбэком вместо `call_sync`.

### R4.5 — ✅ Картинки вне главного потока (G10) — M (плюс отказ от «пиксельной бомбы» по заголовку до gdk-pixbuf)
* **Правка:** превью clipboard, обложки, `save_to_png_bytes` — декод в worker с лимитом размера
  (как `MAX_ICON_BYTES`), миниатюры (≤ 512px) в LRU-кэше на 32 элемента.

### R4.6 — ✅ Никакого синхронного поиска (G7) — S
* **Правка:** `update_results` в show/Ctrl+P/pin/формах → через `SearchFlow` или переранжирование
  последних результатов; на show — один рендер (не `set_text("")` + отдельный поиск).

### R4.7 — ✅ Ноль пробуждений в простое (G12) — M (замер `perf trace` отложен: инструмента нет)
* **Правка:** таймеры 150/120/100/100/250 мс → push из потоков (R4.1); часы и гейты стартуют на
  `map`, останавливаются на `unmap`.
* **Приёмка:** скрытый демон — ≤ 1 пробуждение/с главного цикла (`perf trace -s` или
  `G_DEBUG`/счётчик в `trace.rs` за 60 с).

### R4.8 — ✅ Стоимость нажатия (C17) — M (p95 с 1000×20 КБ — `#[ignore]`-бенч, прогон на целевой машине отложен)
* **Правка:** `search_data()` отдаёт `Arc`-снимки, а не глубокие клоны (`src/app/mod.rs:390-407`);
  clipboard хранит предварительно приведённую к нижнему регистру копию; вкладки браузера —
  кэш по mtime `recovery.jsonlz4`; файловый индекс — карта parent→children для `rescan_dir`/
  `remove_tree`.
* **Приёмка:** p95 поиска не хуже базовой линии из `docs/development.md` (32 мс), с 1000
  записями clipboard по 20 КБ — улучшение.

### R4.9 — ✅ Таймауты и бэкофф у фоновых процессов (C18, C19, G11) — S
* **Правка:** поллер — `run_capped` для `wpctl`/`nmcli`/`nvidia-smi`/`ip`; watcher niri
  запускается только при `NIRI_SOCKET`; любой respawn-цикл — экспоненциальный бэкофф и отказ после
  N немедленных выходов; `WATCHER_RUNNING` для `wl-paste --watch` ставится после первого события
  или 3 с жизни, иначе включается gdk-фолбэк.
* **Тест:** юнит-тест политики бэкоффа (с внедрённым временем — см. R8.4).

---

## R5. Процессы, шаблоны, жизненный цикл

### R5.1 — ⏸ D1. Каждое приложение — в своём scope (C1) — M
* **Правка:** при запуске под systemd — `StartTransientUnit` (D-Bus, `app-zeshicast-<id>-<rand>.scope`,
  как делают GNOME/KDE) с PID ребёнка; без systemd — текущий `spawn_detached`. После этого
  `KillMode=process` из R1.2 можно вернуть к умолчанию.
* **Приёмка:** `systemd-cgls --user` показывает приложения вне `zeshicast.service`; рестарт
  демона их не трогает.

### R5.2 — ⏸ D2. Значения плейсхолдеров вне текста команды (C2, D1.1 #6) — L
* **Правка:** в shell-режиме `{{x}}` заменяется ссылкой на позиционный аргумент/переменную
  (`sh -c 'tmpl' zeshicast "$v1" "$v2"` → `"$1"`), с учётом контекста: в одинарных кавычках
  `'…'"$1"'…'`. Текстовый лексер (~300 строк `scan_shell`) сводится к определению контекста
  кавычек, экранирование исчезает. Калькулятор передаётся в `PlaceholderContext` как зависимость
  (разрывает `placeholders → search::calculator`).
* **Тест:** весь набор P1/P2 прошлого плана + R1.6 проходит без изменения ожиданий по
  поведению; фаззинг значений (`proptest`, 10k случаев) не создаёт маркер.

### R5.3 — ✅ «Run in Terminal» и `Terminal=true` (C11, D1.1 #3) — M (шаблоны `kgx`/`ptyxis` вживую не проверены)
* **Правка:** `services::terminal` возвращает `(program, args)` (чистый построитель), обёртка в
  `ProcessCommand` — в `action`/`app::launch` (разрывает `services → action`); argv передаётся
  терминалу напрямую (`foot -e prog args…`, у каждого терминала — свой шаблон) без `bash -c` и
  склейки; `Terminal=true` из `.desktop` парсится и запускает через терминал.
* **Тесты:** путь с пробелом, `x;reboot.sh`, `Exec=sh -c "a; b"` — argv терминала совпадает с
  ожидаемым; htop из палитры открывается в терминале.

### R5.4 — ✅ `.desktop` по спецификации (C, низкое) — S
* **Правка:** дедуп по desktop-file id; маскированные id (`Hidden`/`NoDisplay` в пользовательском
  override) прячут системную запись; `TryExec`, `OnlyShowIn`/`NotShowIn` (по
  `XDG_CURRENT_DESKTOP`), `Name =` с пробелами.

### R5.5 — ✅ Файловый индекс не «заполняется навсегда» (C9) — M
* **Правка:** при достижении лимита — вытеснение самых глубоких записей из catch-all корней в
  пользу приоритетных; периодическая перестройка (раз в сутки или при заполнении > 95 %);
  счётчик заполненности в логе.
* **Тест:** индекс на лимите принимает новый файл в `~/Downloads`.

### R5.6 — ✅ Жизненный цикл окон (G5, G6, UX) — S (проверка в живом sway отложена)
* **Правка:** `close-request` у кэшированных OSD → hide; на `destroy` — сбросить thread-local;
  non-daemon: на destroy лаунчера — `state = None` и уничтожить OSD (или `app.quit()`); `--toggle`
  при открытой панели закрывает и панель; `--volume` без демона продлевает таймер выхода на
  каждое нажатие; `copy_clipboard_image` — с таймаутом как `copy_text`.

---

## R6. Визуал: контраст и тема

Проверка каждого шага — `scripts/visual-check.sh` в обеих темах + `contrast-check`.

### R6.1 — ✅ Контраст текста по теме (V1, T#7) — S (`scripts/contrast-check.py` зелёный)
* **Правка:** альфы `fg_secondary`/`fg_tertiary` подставляются по теме в `style.rs` (как `ac_*`):
  светлая ≈ 0.80/0.72, тёмная — как сейчас, но tertiary ≥ 4.5:1 и на выделенной строке/карточке;
  поднять разовые 0.35–0.45 (`.osd-notification-close`, `.control-card-icon`, `.media-btn-skip`,
  `.media-art-icon`), `.pref-field-label`.
* **Приёмка:** `contrast-check`: весь текст ≥ 4.5:1 на всех поверхностях (base, selected, card)
  в обеих темах.

### R6.2 — ✅ Текст на акценте (V2, T#8) — S
* **Правка:** `color: white` → `@accent_fg_color` (`style.css:777,1061,1262,1285`), либо ч/б по
  яркости акцента в `style.rs`; кнопка «Copy to clipboard» в clipboard view — нейтральная,
  правило «акцент = выделение» сохраняется.

### R6.3 — ✅ Cairo-цвета из темы (V3, V4, V12-спарклайны) — S (снимки `shots-light` отложены: нужен sway/grim)
* **Правка:** system monitor (`system_monitor.rs:136,188,200,564-572`), window grid
  (`window_grid.rs:280-290,377-381`), спарклайны (`metric_graph.rs:31`) — цвета через
  `style_context().color()`/`lookup_color("ac_amber"/"ac_red")`; данные нейтральные, акцент — только
  выделение.
* **Приёмка:** `shots-light/view-system.png` — видны все полосы; `grid.png` — светлая подложка.

### R6.4 — ✅ Бейдж режима — пилюля (V5) — S (визуально не проверено: нужен sway/grim)
* **Правка:** `mode_badge.set_valign(Center)` (`build.rs:110-112`).

### R6.5 — ✅ Граница лаунчера (V14) — S (визуально не проверено: нужен sway/grim)
* **Правка:** `.launcher-frame { border: 1px solid alpha(@window_fg_color, .12) }`; тень — тем же
  приёмом с margin, что у `.osd-pill` (или отказаться от `box-shadow`, который не рисуется);
  кольцо — не захардкоженный белый.

### R6.6 — ✅ Тень OSD уведомления не обрезана (V15) — S (визуально не проверено: нужен sway/grim)
* **Правка:** margin ≥ 36px или тень меньше (`style.css:1474-1482`).

### R6.7 — ✅ Тема «system» (V20, предупреждение GTK) — S
* **Правка:** `ui_theme = "system"` — `GtkSettings:gtk-interface-color-scheme` (GTK ≥ 4.20) или
  portal `org.freedesktop.appearance color-scheme`, фолбэк — текущий ключ; убрать устаревший
  `set_gtk_application_prefer_dark_theme` (`style.rs:84-85`).

---

## R7. Визуал: сетка, плотность, компоненты (✅ D5 — сделано сейчас, 2026-12-19)

Базовая линия для сравнения — `review/shots2-{dark,light}/`.

| Шаг | Находка | Правка | Объём |
|---|---|---|---|
| ✅ R7.1 | V7 четыре левых края | одна константа отступа 14px; убрать либо CSS-padding, либо margin в коде; плитка-глиф 28px с рамкой | S |
| ✅ R7.2 | V6 плотность не работает | вертикальный margin от плотности (≈2/5px), убрать `min-height` у лейблов; строки 44/52 | S |
| ✅ R7.3 | V8 `* { font-family }` | семейство на `window`, наследование | S |
| ✅ R7.4 | V9 «Actions» прыгает | `CenterBox` или постоянный spacer | S |
| ✅ R7.5 | V10 action panel | символьные иконки через `row_icon()` (FA не в комплекте), `.hotkey-badge` справа, заголовок `action-panel-title`, видимый фильтр | M |
| ✅ R7.6 | V11 пустые состояния | компонент `empty_state(icon, title, hint)` по образцу Notifications; Audio без «radio» и слайдеров на 0, mute — символьные иконки; AI — плейсхолдер не в пузыре, поле ввода с рамкой, Copy/Save/Clear неактивны; Clipboard; Extensions | M |
| ✅ R7.7 | V12 system monitor | чип Net `hexpand(false)`; колонка CPU; имена из basename `cmdline` (а не `comm`, 15 символов) с ellipsize; подпись у «kill selected» | M |
| ✅ R7.8 | V13 стоковые контролы | стиль `dropdown > button`, `.linked > button` как `.widget-btn`; иерархия Preferences (подписи — основной цвет, сайдбар — тише); сайдбар ≈170px; единый стиль выделения | M |
| ✅ R7.9 | V17 мёртвый CSS | удалить мёртвые селекторы, добавить правила для `keycap-badge`/`grid-hints-box`/`control-card-glyph`/`osd-level-bar` (или переименовать в существующие), разделить заимствованные классы на нейтральные `.meta-text`/`.toolbar`; тест «каждый класс из кода имеет правило и наоборот» (списки ревью — `code_classes.txt`/`css_classes.txt`) | M |
| ✅ R7.10 | V18 шкала шрифтов | пол 11px; поиск в sub-view = root; превью шрифта без обрезки; числа Dashboard — решить и записать в `DESIGN.md` | S |
| ✅ R7.11 | V19 движение и мелочи | `row-enter` только на первый рендер после показа; OSD-полоса уважает `gtk-enable-animations`; emoji hover без сдвига; одно кольцо фокуса на Dashboard; клиппинг «T» в «Temp»; Window grid — однородный `Grid`, без дублирующего заголовка, отступ 14px | M |
| ✅ R7.12 | V20 документы | `docs/DESIGN.md`, `PRODUCT.md` — фактические токены (`@accent_color`, 11px/500 sentence case), правило «данные нейтральны» | S |

Сделано вместе с двумя дизайн-ревью (hallmark, impeccable) и решениями владельца:
* выделение — одна полоса 3px слева и заливка .12 / .10, больше ничего у левого края не живёт;
* одна клавиша-кап `keycap` (Ctrl+K, подсказки в подвале, Window grid), без «·»-строк в UI;
* `GUTTER` 14 и `ICON_SLOT` 28 в `widgets.rs`, строки 44/52;
* тест `tests/css_class_coverage.rs` — каждый класс из кода имеет правило и наоборот;
* `scripts/contrast-check.py` проверяет и трек слайдера (3:1), и бейдж на выделенной строке.

Проверено в headless sway (`scripts/visual-check.sh`, обе темы) и на кадрах для README
(`scripts/readme-shots.sh`). Не сделано: подписи у иконок корневого списка без текста (C8 —
решение владельца), живая проверка `ActionInvoked` через `notify-send --action`.

---

## R8. Архитектура (deslop) и UI-слой

### R8.1 — ✅ Разрыв корневого цикла из 8 модулей (D1.1) — M (0 `module-cycle` в обычной и GUI-сборке)
Шесть обратных связей (по `deslop_plan.md`, проверено):

| # | Связь | Куда переносим | Совмещено с |
|---|---|---|---|
| 1 | `search → app`: `CalcHistoryEntry`, `preference_enabled_value` | `search::calculator` и `config` | — |
| 2 | `services → search`: `MAX_CLIPBOARD_ENTRIES` | `services::clipboard_store` (владелец лимита) | R1.1 |
| 3 | `services → action`: `ProcessCommand` в `terminal` | чистый построитель `(program, args)` | R5.3 |
| 4 | `config → services`: `KEY_FILE`, `export_key` | экспорт/импорт → `services::backup` (в `config` — TOML, пути, `write_file_atomic`) | R1.9 |
| 5 | `action → search`: `web::execute_http_request` | `services::http` | — |
| 6 | `placeholders → search`: `Calculator`, `format_number` | калькулятор как зависимость контекста или модуль ниже обоих | R5.2 |

* **Приёмка:** `deslop-please` — 0 `module-cycle`; публичный API крейта (`cli`, `--extension-*`)
  не меняется.

### R8.2 — ✅ при R1.1. Цикл `app::preferences ↔ app::clipboard` (D1.2)

### R8.3 — 🔜 Широкие директории: переносы без логики (D2 + `src/ui`) — M
* **Порядок:** после R1–R5; каждый перенос — отдельный коммит «move only», `pub(crate) use` в
  `mod.rs` для минимального шума; `git log --follow` сохраняет историю.
* `src/` (19, а с `ui/` — 20 → ≤ 15): `src/extensions/` (`extensions`, `extension_install`,
  `extension_lint`); `src/observability/` (`logging`, `trace`, `audit`); `src/cli/` (`cli`,
  `dmenu`, `deeplink`) — третья группа нужна из-за `ui/`.
* `src/search/` (26 → 6): `files/`, `system/`, `tools/`, `catalog/` + `mod.rs`, `snapshot.rs`
  (разбивка из `deslop_plan.md`, ⏸ D6 по названиям).
* `src/services/` (23 → 7): `hardware/`, `desktop/`, `persistence/`, `system/` + `mod.rs`,
  `extension_protocol.rs`, `local_ai.rs`.
* `src/ui/` (23 → ≤ 15, линтер сейчас не видит): `ui/osd/` (`osd`, `notify_server`),
  `ui/panels/` (`panels`, `forms`, `action_panel_controller`, `preferences`),
  `ui/capture/` (`clipboard_capture`), `ui/launcher/` (+ `launcher_helpers`, `launcher_views`,
  `search_flow`, `keybindings`, `navigation`).
* **Приёмка:** `deslop-please` — 0 `wide-directory`, включая `src/ui` (R8.5).

### R8.4 — ✅ `time-in-test` (D3, 25 → 0 или осознанный allowlist) — M (осталось 11 осознанных записей в `.deslop-please.allow` с причинами)
* **Группа A (6):** temp-директории через `tempfile::TempDir` (уже зависимость).
* **Группа B (7):** TTL-кэши и debounce принимают время аргументом (`Duration` от базовой точки
  или трейт `Clock`); тесты подают `t=0`, `t=TTL+1ms`. Тот же `Clock` — для бэкоффа R4.9 и
  generation-логики R2.1. `file_search_over_ten_thousand_entries_is_fast` → проверка корректности
  в юнит-тесте, замер — в `#[ignore]`-бенче.
* **Группа C (12):** готовность ребёнка/индекса — через pipe-маркер, канал или `Condvar`, а не
  `sleep`; тесты, которые сознательно меряют wall-clock таймауты ОС (`run_capped_kills_…`,
  таймаут внука в `extension_protocol`), — в `.deslop-please.allow` с комментарием «почему».

### R8.5 — ✅ Линтер видит UI (слепое пятно) — S
* **Правка:** выяснить, умеет ли `deslop-please` учитывать cfg-фичи; если нет — прогон в CI с
  временно снятым `#[cfg(feature = "gui")]` (скрипт), либо issue в апстрим. Цель — чтобы
  `long-file`, `tangle`, `field-leak` и `wide-directory` проверялись и для `src/ui`.

### R8.6 — ✅ Разбор `build_ui` (G, здоровье кода) — L
* **Правка:** `LauncherContext` (общий struct вместо 15–20 аргументов; `LauncherUi` уже есть,
  расширить), по модулю на view с `fn wire(ctx: &LauncherContext)`; единая диспетчеризация вместо
  дубля `build.rs:360-446` / `run.rs:188-291`; снять `#![allow(clippy::too_many_arguments)]`.
* **Зависит от:** R2.14 (таблица клавиш), R4.1 (хелпер потоков) — иначе придётся переписывать дважды.
* **Приёмка:** ни одной функции > 200 строк в `src/ui`; `clippy::too_many_arguments` без allow.

---

## R9. Тесты и защита от регрессий

### R9.1 — ✅ Инварианты приватности на диске — S
* Тесты, которые открывают файл БД/кэш и проверяют отсутствие открытого текста: clipboard в
  `usage` (R1.7), исключённые пути в `files` (R1.8), архив экспорта (R1.9), private mode.

### R9.2 — 🔜 Визуальный харнесс в CI (необязательно, ⏸ D6) — M
* `scripts/visual-check.sh` в отдельном CI-job (headless sway + grim работают без GPU): 0
  «Theme parser error», `contrast-check` зелёный, скриншоты — артефакт job для ручного сравнения.

### R9.3 — ✅ Тесты клавиатурных решений — S
* Чистые функции решений (Enter: Run/Defer/Proceed; Esc: pop/close/clear; печатная клавиша:
  refocus) покрываются юнит-тестами (R2.1, R2.2, R2.3, R2.6). Живые прогоны с `wtype` — только с
  проверкой зависших клиентов из `measure.sh`.

### R9.4 — ✅ Тест «нет тихих ошибок» — S
* Скрипт в CI: `eprintln!`/`let _ =` на результатах `execute`/`copy`/`save` в `src/ui` — только из
  allowlist (R3.2).

### R9.5 — ✅ deslop-please в CI и flake — S
* `deslop-please` в `flake.nix` checks и в `.github/workflows`; правило в `AGENTS.md`/
  `docs/development.md` («новый код не добавляет циклов и широких директорий»); allowlist из R0.2
  уменьшается с каждой фазой.

---

## Решения владельца

| # | Вопрос | Варианты | Рекомендация |
|---|---|---|---|
| D1 | Изоляция запущенных приложений (R5.1) | только `KillMode=process` · transient scope на каждое приложение | scope: так делают GNOME/KDE, плюс видно в `systemd-cgls`; `KillMode` — сразу как стоп-гап |
| D2 | Плейсхолдеры через позиционные аргументы (R5.2) | оставить экранирование текста (+R1.6) · перейти на `"$1"` | перейти: убирает класс уязвимостей; совместимо, если шаблоны не используют `{{x}}` как фрагмент кода (проверить свои команды и 3 расширения) |
| D3 | Enter в Clipboard/Snippets view (R2.8) | копировать и остаться · вставить и закрыть по преференсу | по преференсу, как в root |
| D4 | Светлая тема — поддерживается официально? | да (R6 целиком) · нет (только тёмная, светлую убрать из настроек) | да: стоимость R6 — около дня |
| D5 | R7 сейчас или в рамках редизайна (✅ решено: сейчас) | сейчас · свернуть в редизайн | R6 сейчас (это корректность), R7 — в редизайн, с `review/shots2-*` как «до» |
| D6 | deslop и визуальный харнесс в CI; названия групп директорий | блокирующие · информационные | deslop — блокирующий с allowlist; визуальный — информационный (артефакт) |
| D7 | Закрывать лаунчер по клику мимо / потере фокуса | да · нет | да, как в Raycast; на layer-shell — по `notify::is-active` |
| D8 | Выключение «Notification history» выключает весь сервер уведомлений | разделить на две настройки · оставить | разделить: «Show notifications» и «Keep history» |

---

## Унаследовано из плана 2026-10-04

Не перепроверялось в этом ревью и остаётся открытым: **N-5** (`join()` читателя расширения
виснет на внуках, `src/services/extension_protocol.rs:135-141`), **N-7** (`artUrl`), **N-15**.
Перенести в R5 при работе над процессами.

## Не входит в план (решения владельца, `project_state`)

i18n (Q3.4 — не нужно), трей (G2 — нет), AUR (Q4.4 — отказ), DDC-яркость (только подсветка
ноутбука).
