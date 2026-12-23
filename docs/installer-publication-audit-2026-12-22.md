# Аудит публикации установщика — 2026-12-22

В текущем исходном коде версионный релиз и постоянная копия публиковались отдельно, но очистка прежних версий выполнялась до проверки фактического Latest. Главная сайта, README и чтение установщика Electron использовали постоянный тег. Дата на сайте показывала изменение файла копии, а не публикацию версии.

Проверенный текущий артефакт: `installer-v0.0.74`; SHA-256 скачанного EXE:
`68c85e55ffca281640d412b97ece7d84661479c9efc08c3e0813024d9bda865e`. Метаданные скачивания постоянной копии совпадали с версионным артефактом; отдельная проверка байтов копии в рамках этого аудита не выполнена.

После исправления:
- официальный сайт и README указывают на GitHub Latest, который должен быть опубликованным версионным installer release; дата берётся из published_at;
- Electron сначала читает версионный Latest, при отсутствии версионного Latest выбирает новейший опубликованный версионный релиз через существующую пагинацию; постоянный тег — только если таких релизов нет; проверка installerVersion/commit/branch/размера/SHA-256 сохранена;
- публикация проверяет манифест и EXE, метаданные обоих релизов, реальный Latest и только затем удаляет более старые версионные теги;
- постоянный тег остаётся публичным исключительно для старых ссылок и не назначается Latest. GitHub не поддерживает атомарную замену пары файлов копии; проверка целостности клиента обязательна.

Проверки добавлены в CI, локально тесты и сборки не выполнялись. Следующий релиз должен быть проверен по API Latest, прямой загрузке нового EXE, SHA-256 обоих адресов и отсутствию старого версионного тега только после успешной публикации. Реальная установка этим аудитом не подтверждена.

## Publication 75 verified

Installer 0.0.000075 is now the canonical Latest. Both downloaded EXE and JSON files match the legacy compatibility alias exactly; older versioned installer 74 and its tag have been removed. See the [actual artifact hashes and Windows CI evidence](installer-runtime-recovery-20261222.md#published-installer-75-confirmed-evidence-22-december-2026). The previous URL remains compatible and no stale installer is distributed by that alias.

## 23 December: release 76 evidence and single-release decision

All eight workflows for [202e953](https://github.com/rkfsociety/EvoHime/commit/202e953dd69e5587529eaf277becb094c39881e7) passed. Windows [installation and recovery CI](https://github.com/rkfsociety/EvoHime/actions/runs/51259697766) confirmed clean installation, default uninstall, residual legacy reinstall and targeted real runtime recovery. Installer 76 and the legacy alias were independently downloaded and matched exactly: EXE 118997282 bytes, SHA-256 `7a22d3c0339711edacbc52c6f6c355942665a4e2c9515db2413ecf8b86ec9508`; JSON SHA-256 `efac85e138486d128f56f439bde9274d1c443204fd7c3775e5bdb84b025ee4ee`, updater 171. Live user-device installation was not tested.

Решение владельца от 23.12: оставить один опубликованный версионный установщик, даже если прежняя прямая ссылка перестанет работать. Историческая копия была полноценным публичным релизом, а не переадресацией GitHub. Router теперь проверяет версионный тег из release-versions/installer.txt, publisher не создаёт постоянный тег и удаляет его только после проверки опубликованного канонического артефакта и Latest. После этого удаляются старые версионные теги и проверяется, что остался ровно один актуальный релиз установщика. На момент изменения исходников результат этих новых CI-гейтов ещё не подтверждён.

Старые версии клиента, использующие прежний адрес для восстановления, могут потребовать ручного скачивания [актуального установщика](https://github.com/rkfsociety/EvoHime/releases/latest/download/EvoHime-Setup.exe). Данные пользователя не нужно удалять. Модульные релизы и Android не входят в область этой очистки.

## Installer 77 verified — 23 December

The only published installer is [installer-v0.0.000077](https://github.com/rkfsociety/EvoHime/releases/latest). GitHub API confirms both the old permanent release/tag and v76 release/tag return 404. Other module releases were not part of this cleanup. All seven workflows for [2b54d43](https://github.com/rkfsociety/EvoHime/commit/2b54d43bddc962bfe82ef77389bd2d06d740cbd2) passed; [Windows installer build and smoke](https://github.com/rkfsociety/EvoHime/actions/runs/51261821147) again passed clean install/uninstall, residual legacy reinstall and targeted real runtime recovery.

Downloaded directly through GitHub Latest: EXE 118997274 bytes, SHA-256 `bd3174c9d31f53d876237392e2f7497fe09b3f5808ef134bd817fe5971abd2fb`; JSON SHA-256 `c27a5f23d1ba62d20c4379e79cd15c50a61a70f857f6610dbb94139cc8c738ba`. Manifest confirms installer 77, updater 171 and commit 2b54d43bddc962bfe82ef77389bd2d06d740cbd2. No live user-device installation was tested.
