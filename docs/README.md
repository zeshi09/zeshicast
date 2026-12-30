# Zeshicast Documentation Index

Добро пожаловать в единую директорию документации проекта **Zeshicast** — клавиатурного лаунчера нового поколения для Linux (Wayland / GTK4).

---

## 📚 Действующие документы

### Разработка и дизайн

- [📄 Developer Guide (`development.md`)](development.md) — сборка, тесты (`cargo test --features gui`), линтинг, локальная разработка.
- [📄 Design Brief (`DESIGN.md`)](DESIGN.md) — дизайн-бриф направления C: токены, выделение, футер, акцент.

### Расширения

- [📄 Writing Extensions (`extensions.md`)](extensions.md) — манифест, права, JSON-RPC-протокол, лимиты, шаблон; схема `resources/extension.schema.json`.
- [📄 Extension Registry (`extensions-registry.md`)](extensions-registry.md) — формат записи реестра, проверки `--extension-install` (sha256, права, распаковка только в `extensions/`), `mkZeshicastExtension` для Nix.

### Безопасность и приватность

- [📄 Security Policy & Threat Model (`security.md`)](security.md) — модель угроз, права расширений, атомарная запись файлов.
- [📄 Privacy & Data Retention (`privacy.md`)](privacy.md) — что хранится, как долго, приватный режим, маскирование секретов.

### Планы

- [📄 Product Plan 2026-11-02 (`product-plan-2026-11-02.md`)](product-plan-2026-11-02.md) — действующий продуктовый план: фазы Q0–Q8, гейты владельца, метрики.
- [📄 Remediation Plan 2026-12-15 (`remediation-plan-2026-12-15.md`)](remediation-plan-2026-12-15.md) — план исправлений по ревью v0.4.0.

---

## 🗄 История

Старые ревью, планы и сравнения. Они описывают состояние на свою дату и не обновляются; статусы внутри них могли устареть.

### Ревью и приёмка

- [`full-review-2026-08-23.md`](full-review-2026-08-23.md) — аудит архитектуры, безопасности и тестов.
- [`full-review-2026-09-11.md`](full-review-2026-09-11.md) — ревью-основание плана исправлений (B-1…M-18).
- [`remediation-acceptance.md`](remediation-acceptance.md) — приёмка плана 2026-09-11: находка → шаг → коммит → тест.
- [`full-review-2026-10-04.md`](full-review-2026-10-04.md) — полное ревью перед планом 2026-10-04.
- [`ui-ux-review-2026-10-05.md`](ui-ux-review-2026-10-05.md) — ревью интерфейса; часть пунктов не подтвердилась (см. план 2026-12-15).
- [`product-review-2026-11-02.md`](product-review-2026-11-02.md) — ревью и сравнение с Raycast 2.0 и Vicinae v0.29.2, основание плана 2026-11-02.
- [`vicinae-comparison-2026-09-19.md`](vicinae-comparison-2026-09-19.md) — сравнение с Vicinae v0.29.0.

### Прежние планы и идеи

- [`MASTER_PLAN.md`](MASTER_PLAN.md) — первый продуктовый план: стек и вехи.
- [`ACTION_PLAN_2026-08-23.md`](ACTION_PLAN_2026-08-23.md) — план по замечаниям аудита 2026-08-23.
- [`remediation-plan-2026-09-11.md`](remediation-plan-2026-09-11.md) — выполнен.
- [`remediation-plan-2026-10-04.md`](remediation-plan-2026-10-04.md) — план по ревью 2026-10-04.
- [`product-plan-2026-09-19.md`](product-plan-2026-09-19.md) — заменён планом 2026-11-02.
- [`live-updates-osd-plan-2026-11-03.md`](live-updates-osd-plan-2026-11-03.md) — живые данные и OSD громкости/яркости.
- [`design-system-plan.md`](design-system-plan.md) — дизайн-система до направления C (заменена `DESIGN.md`).
- [`vicinae-parity-roadmap.md`](vicinae-parity-roadmap.md) — дорожная карта паритета с Vicinae/Raycast.
- [`linux-command-center-plan.md`](linux-command-center-plan.md) — концепция командного центра.
- [`raycast-linux-features.md`](raycast-linux-features.md) — матрица возможностей Zeshicast и Raycast.

### Архив (`archive/`)

- [📁 docs/archive/ai_audits/](archive/ai_audits/README.md) — **Завершённые AI-аудиты**
  - [📄 code_review.md](archive/ai_audits/code_review.md) — Исправление TOCTOU, `statvfs`, двойного экранирования и дрифта таймера.
  - [📄 refactoring_audit.md](archive/ai_audits/refactoring_audit.md) — Завершённый рефакторинг (`RUST-001` — `RUST-006`).
- [📄 FULL_REVIEW.md](archive/FULL_REVIEW.md) — Полный технический обзор (2026-06-27).
- [📄 ACTION_PLAN_FULL_REVIEW.md](archive/ACTION_PLAN_FULL_REVIEW.md) — Полный исполнительный план действий (2026-06-27) — Все этапы P0–EXT закрыты.
- [📄 ACTION_PLAN_2026-06-18.md](archive/ACTION_PLAN_2026-06-18.md) — Ранний план безопасности и производительности (2026-06-18) — Закрыт.
- [📄 BACKLOG.md](archive/BACKLOG.md) — Исторический бэклог задач.
