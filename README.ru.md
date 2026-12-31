<div align="center">
  <img src="assets/branding/curlforge.svg" alt="Логотип CurlForge" width="88" height="88" />
  <h1>CurlForge</h1>
  <p><strong>Нативное рабочее пространство cURL для Linux.</strong></p>
  <p>
    <a href="#установка">Установка</a> ·
    <a href="#быстрый-старт">Быстрый старт</a> ·
    <a href="#внешние-адаптеры">Адаптеры</a> ·
    <a href="docs/user-guide.md">Руководство</a> ·
    <a href="README.md">English</a>
  </p>
  <p>
    <img alt="Version" src="https://img.shields.io/badge/version-0.1.0-76B9FF?style=flat-square" />
    <img alt="Platform" src="https://img.shields.io/badge/platform-Linux%20%7C%20Wayland-202630?style=flat-square" />
    <img alt="License" src="https://img.shields.io/badge/license-MIT-F3AC62?style=flat-square" />
  </p>
</div>

<p align="center">
  <img src="assets/demos/quick-start.gif" alt="Быстрый старт CurlForge: создание запроса, вставка cURL, форматирование, отправка и просмотр JSON" width="900" />
</p>

> CurlForge — локальное десктопное приложение для Linux на базе **Rust**, **GPUI** и **GPUI Kit**. Оно предназначено для редактирования команд cURL, работы с профилями переменных, хранения секретов в системном keyring, выполнения запросов через системный `curl`, просмотра ответов и сравнения результатов.

## Зачем нужен CurlForge?

Если вы уже работаете с командами cURL из документации, задач или логов, CurlForge позволяет оставаться в формате **обычного cURL**:

- Вставьте готовую команду, отформатируйте её и вынесите повторяющиеся или чувствительные значения в типизированные переменные.
- Используйте разные наборы значений (**профили**) для одного шаблона запроса.
- Режимы **Template** и **Resolved** строятся через один проверенный пайплайн без запуска через shell (`sh -c`).
- Преобразуйте собственные форматы конфигураций в шаблоны cURL с помощью **внешних адаптеров**.
- Все данные хранятся локально в SQLite, а секреты — в системном keyring. Нет аккаунтов, облака и телеметрии.

CurlForge сосредоточен на сценариях вокруг cURL и не пытается заменить все возможности Postman.

## Возможности

- **Нативный Linux-интерфейс (Wayland-first):** Rust, GPUI и GPUI Kit — без Electron, WebView и локального сервера.
- **Редактор cURL (`Template` / `Resolved`):** многострочное редактирование, подсветка синтаксиса, номера строк, поиск (`Ctrl+F`), Undo/Redo и отменяемое форматирование (`Ctrl+Shift+F`).
- **Переменные и профили:** типы `Text`, `Number`, `Date` и `Secret`, контекстная подстановка в JSON (`"{{name}}"` и числовой `{{resourceId}}`), независимые профили для каждого запроса.
- **Секреты в системном keyring:** значения `Secret` сохраняются через Freedesktop Secret Service (`ksecretd`/KWallet6 или GNOME Keyring) и никогда не пишутся открытым текстом в SQLite. Если keyring недоступен, секреты остаются только в памяти с предупреждением.
- **Безопасное выполнение HTTP:** прямой запуск системного `curl >= 8.3.0` (`-q --globoff --proto =http,https --proto-redir =http,https --config -`), отмена запроса, тайм-ауты по умолчанию (`10 с` подключение / `60 с` всего) и потоковый лимит ответа `20 МиБ`.
- **Просмотр ответов:** `Pretty`, виртуализированный `Tree`, неизменённые байты `Raw` и `Headers`. Строгий разбор JSON (`serde_json` с `arbitrary_precision`) и безопасный XML (`quick-xml` без DTD и внешних сущностей).
- **История и сравнение ответов:** постоянная история в SQLite (по умолчанию: `30 дней`, `100 запусков на запрос`, `500 МиБ` логического размера), закрепление записей, безопасное восстановление снимков, **Text Diff** (`similar`) и точный десятичный **JSON Diff** (без `f64`).
- **Коллекции и Drag & Drop:** вложенные коллекции, поиск по списку, `Quick Search` (`Ctrl+P`) и нативный Drag & Drop с авто-раскрытием папок, автопрокруткой у краёв и отменой по `Escape`.
- **Внешние адаптеры (Protocol v1):** отдельные исполняемые программы (JSON через `stdin`/`stdout`) на любом языке.
- **Внешний вид и клавиатура:** 13 встроенных тем (7 тёмных, 6 светлых), режим `System` (Wayland `org.freedesktop.appearance`), плотность `Compact` / `Comfortable` / `Spacious`, размер шрифта редактора `11–22 px`, вертикальная и горизонтальная раскладки и Command Palette (`Ctrl+Shift+P`).

## Установка

Файлы релизов (после публикации `v0.1.0`) будут доступны на странице **[GitHub Releases](https://github.com/BloodyAngel22/curlforge/releases)**:

- `curlforge-0.1.0-linux-x86_64.tar.gz` — готовый архив для Linux с пользовательским установщиком
- `CurlForge-0.1.0-x86_64.AppImage` — переносимый пакет AppImage
- `SHA256SUMS` — контрольные суммы SHA-256 для проверки загруженных файлов

> **Совместимость:** готовые бинарники `v0.1.0` собраны на **Ubuntu 24.04 LTS** и требуют **`glibc >= 2.39`** и системный **`curl >= 8.3.0`**. На более старых дистрибутивах соберите приложение из исходного кода. Подробнее: [docs/installation.md](docs/installation.md).

### 1. Готовый архив (`.tar.gz`)

```bash
tar -xzf curlforge-0.1.0-linux-x86_64.tar.gz
cd curlforge-0.1.0-linux-x86_64
./install.sh
```

Установка выполняется в `~/.local/bin` и `$XDG_DATA_HOME` без `sudo`. Удаление через `./uninstall.sh` сохраняет все пользовательские данные и секреты в keyring.

### 2. AppImage

```bash
chmod +x CurlForge-0.1.0-x86_64.AppImage
./CurlForge-0.1.0-x86_64.AppImage
```

Без FUSE: `./CurlForge-0.1.0-x86_64.AppImage --appimage-extract && ./squashfs-root/AppRun`.

### 3. Сборка из исходного кода

Требуются Rust **`>= 1.95`** (проверено на `1.100.1`), системный `curl >= 8.3.0` и системные библиотеки для сборки GPUI (см. список пакетов для Fedora, Ubuntu/Debian и Arch Linux в [docs/installation.md](docs/installation.md)).

```bash
git clone https://github.com/BloodyAngel22/curlforge.git
cd curlforge
cargo build --release --locked
./target/release/curlforge
```

## Быстрый старт

### Вариант A: публичный тестовый API (проверен)

1. Нажмите `Ctrl+N` (или **+**), чтобы создать новый запрос.
2. Вставьте команду:
   ```bash
   curl -X GET 'https://httpbin.org/get?status=paid&limit=5' -H 'Accept: application/json'
   ```
3. Нажмите `Ctrl+Shift+F` для форматирования.
4. Выделите `paid`, нажмите `Ctrl+Shift+E` и создайте переменную.
5. Нажмите `Ctrl+Enter` (или **Send**), чтобы получить реальный ответ `200 OK` в формате JSON.

### Вариант B: полностью локальный демо-сервер

Запустите встроенный локальный сервер на Python (только стандартная библиотека, без интернета):

```bash
python3 examples/demo/server.py --port 8787
```

После этого вставьте и выполните в CurlForge:

```bash
curl -X GET 'http://127.0.0.1:8787/v1/orders?status=paid&limit=3' -H 'Accept: application/json'
```

## Переменные и профили

Каждый запрос содержит один шаблон cURL и общий набор определений переменных для всех профилей (`Staging`, `Production` и т. д.).

- Значения **`Text`**, **`Number`** и **`Date`** проверяются и хранятся отдельно для каждого профиля.
- Значения **`Secret`** хранятся в системном keyring (`curlforge:secret:<uuid>`) и не попадают в открытый текст SQLite и историю.
- Переключение профиля сразу обновляет **Variables** и **Resolved**, не затрагивая уже выполняющийся запрос.

<p align="center">
  <img src="assets/demos/variables-profiles.gif" alt="Переключение профилей Staging и Production с предпросмотром Resolved" width="900" />
</p>

## Внешние адаптеры

Внешние адаптеры преобразуют произвольные исходные данные (например, JSON-конфигурации или пары `key=value`) в шаблон cURL с переменными:

```text
Исходные данные → Внешний адаптер (stdin/stdout JSON) → Шаблон cURL + переменные → CurlForge
```

Откройте **Adapters** в левом нижнем углу (или `Ctrl+Shift+P` → **Manage adapters**), чтобы установить адаптер. Затем нажмите **Import request**, вставьте исходные данные, нажмите **Convert**, проверьте отформатированный cURL и обнаруженные переменные (секреты скрываются) и нажмите **Import request**.

Готовые рабочие примеры (только stdlib):

- **Python (JSON-конфиг):** [`examples/adapters/python/`](examples/adapters/python/)
- **Go (JSON-конфиг):** [`examples/adapters/go/`](examples/adapters/go/)
- **Python (`key=value` текст):** [`examples/adapters/kv-example/`](examples/adapters/kv-example/)

<p align="center">
  <img src="assets/demos/adapter-import.gif" alt="Импорт запроса через внешний адаптер: просмотр адаптеров, ввод JSON, Convert, скрытый секрет, Import и Send" width="900" />
</p>

Подробное руководство: [docs/adapter-development.md](docs/adapter-development.md) и спецификация [docs/adapter-protocol.md](docs/adapter-protocol.md).

## История и сравнение ответов

Переключите область ответа **`Response | History`**, чтобы просматривать прошлые запуски, фильтровать по статусу или профилю, закреплять важные записи, безопасно восстанавливать снимки и сравнивать два ответа в режимах **Text Diff** и точного **JSON Diff**.

<p align="center">
  <img src="assets/demos/history-diff.gif" alt="История запросов: сравнение ответов в Text Diff и точном JSON Diff с дельтами и процентами" width="900" />
</p>

## Коллекции

Организуйте запросы во вложенные коллекции, перемещайте их с помощью нативного Drag & Drop (с авто-раскрытием папок, автопрокруткой у краёв и отменой по `Escape`) и быстро находите нужные запросы через поиск или **Quick Search** (`Ctrl+P`).

<p align="center">
  <img src="assets/demos/collections.gif" alt="Перетаскивание запросов между коллекциями и быстрый поиск" width="900" />
</p>

## Внешний вид

Откройте **Settings** (`Ctrl+,`) → **Appearance**, чтобы выбрать режим `System`, `Light` или `Dark`, одну из 13 тем (7 тёмных, 6 светлых), плотность интерфейса (`Compact`, `Comfortable`, `Spacious`) и размер шрифта редактора (`11–22 px`).

<p align="center">
  <img src="assets/demos/appearance.gif" alt="Переключение тёмных и светлых тем, плотности интерфейса и размера шрифта редактора" width="900" />
</p>

## Безопасность и хранение данных

- **Каталог данных:** `$XDG_DATA_HOME/curlforge/` (по умолчанию `~/.local/share/curlforge/`), права `0700` на каталоги и `0600` на файлы.
- **База SQLite не зашифрована:** в системном keyring хранятся только переменные типа `Secret`. Текст шаблонов, обычные переменные, буфер обмена при копировании **Resolved** и сырые тела ответов не шифруются и не очищаются автоматически.
- **Внешние адаптеры — доверенные локальные программы** (без sandbox). Проверяйте исходный код адаптера перед установкой.
- **Важно про изоляцию:** изменение только переменных `XDG_*` изолирует SQLite, историю и адаптеры, но **не** изолирует системный Secret Service (`KWallet` / `GNOME Keyring`). Для полностью изолированных тестов и демо используйте отдельную `dbus-run-session`.
- **Телеметрия, аналитика и облачная синхронизация отсутствуют.**

Подробнее: [docs/security.md](docs/security.md).

## Документация

Документация на английском языке:

- [Installation Guide](docs/installation.md)
- [User Guide](docs/user-guide.md)
- [Adapter Development Guide](docs/adapter-development.md)
- [Adapter Protocol v1](docs/adapter-protocol.md)
- [Security & Data Storage](docs/security.md)
- [Color Themes & Attribution](docs/themes.md)
- [Design System](docs/design-system.md)
- [Manual Release Process](docs/release-process.md)
- [Changelog](CHANGELOG.md)
- [Сценарии записи демонстрационных GIF](examples/demo/README.md)

## Проверки и вклад в проект

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked
cargo build --release --locked
git diff --check
```

Правила участия: [CONTRIBUTING.md](CONTRIBUTING.md) и [SECURITY.md](SECURITY.md).

## Лицензия

CurlForge распространяется по лицензии [MIT License](LICENSE). Информация о сторонних компонентах и полные тексты их лицензий находятся в [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) и каталоге [`licenses/`](licenses/).
