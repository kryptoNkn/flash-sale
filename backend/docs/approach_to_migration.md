# Миграции: подход и историческая проверка

Ниже сохранены план переноса остатков и результаты раннего этапа с тремя миграциями. Это не результат проверки текущих 13 миграций. Сейчас sku, warehouses и stock уже созданы, но products.stock не удалён и автоматического переноса данных нет. Актуальная схема и требования к заполнению seller_id описаны в [модели данных](database-design.md).

Старые миграции лучше не менять, тк они уже применились к бд. Если нужно изменить поведение, то лучше создать новую миграцию и в ней все описать.

Остаток храню в stock.available_quantity, а не в products.stock. Перенос сделаю новой миграцией в #7, когда появятся таблицы sku и warehouses. Старую миграцию с products.stock не меняю: она уже применена.

Для каждого существующего товара создаётся один артикул. Склад для этих остатков один. Затем количество из products.stock переносится в stock: sku_id этого артикула, id склада, available_quantity = products.stock. После переноса удаляю колонку products.stock и CHECK (stock >= 0). Если удалить колонку раньше, текущее количество будет некуда записать.

# проверка ограничений бд

1. акция с корректными датами начала и окончания успешно добавилась в бд
2. при добавлении товара с несуществующим sale_id бд отклоняет запрос, тк такой акции нет в таблице sales
3. при попытке создать акцию, у которой дата окончания раньше даты начала, бд выдает ошибку sales_ends_after_starts. это подтверждает, что проверка дат работает
4. при попытке удалить акцию, к которой привязан товар, бд выдает ошибку внешнего ключа. это означает, что нельзя удалить акцию, пока на неё ссылаются товары
5. при попытке указать отрицательное количество товара (stock = -1) сработало ограничение products_stock_non_negative, которое запрещает отрицательные остатки

В первой миграции у products.sale_id указано только REFERENCES sales(id). В PostgreSQL это означает ON DELETE NO ACTION по умолчанию. В пункте 4 я уже проверил, что удалить акцию, к которой привязаны товары, нельзя. Поэтому новая миграция не вводит этот запрет, а меняет способ его проверки.

RESTRICT и NO ACTION работают похоже: оба не дают удалить акцию, если на неё ссылаются товары. Разница в том, когда именно PostgreSQL проверяет ограничение.

При NO ACTION проверка обычно выполняется в конце оператора. Если ограничение отложенное, ошибку можно получить только при COMMIT. Например, в одной транзакции сначала удалить акцию, а потом товары, которые на неё ссылаются.

При RESTRICT проверка происходит сразу, и отложить её нельзя. Если на акцию ещё ссылается хотя бы один товар, удаление завершится ошибкой. Даже если после этого в той же транзакции планировалось удалить и сами товары.

Миграция нужна, чтобы в схеме было явно написано ON DELETE RESTRICT, как у остальных внешних ключей модели, а не оставалось значение по умолчанию.

# команды и результаты

```text
DATABASE_URL=postgres://flashsale:flashsale@127.0.0.1:5434/flashsale_empty sqlx migrate run
Applied 20261002112454/migrate create sales
Applied 20261003114353/migrate create products
Applied 20261017180200/migrate products sale id restrict
```

1. Акция с верными датами записалась:
```sql
INSERT INTO sales (title, starts_at, ends_at)
VALUES ('Весенняя', '2026-05-01 10:00+00', '2026-05-02 10:00+00')
RETURNING id, title;
```
```text
INSERT 0 1
```
2. Товар с несуществующим `sale_id`:
```sql
INSERT INTO products (sale_id, title, stock)
VALUES ('00000000-0000-0000-0000-000000000001', 'Наушники', 10);
```
```text
ERROR:  insert or update on table "products" violates foreign key constraint "products_sale_id_fkey"
DETAIL:  Key (sale_id)=(00000000-0000-0000-0000-000000000001) is not present in table "sales".
```
3. `ends_at` раньше `starts_at`:
```sql
INSERT INTO sales (title, starts_at, ends_at)
VALUES ('Плохие даты', '2026-05-02 10:00+00', '2026-05-01 10:00+00');
```
```text
ERROR:  new row for relation "sales" violates check constraint "sales_ends_after_starts"
DETAIL:  Failing row contains (..., Плохие даты, 2026-05-02 10:00:00+00, 2026-05-01 10:00:00+00, ...).
```
4. Удаление акции, у которой уже есть товар:
```sql
INSERT INTO products (sale_id, title, stock)
SELECT id, 'Наушники', 10 FROM sales WHERE title = 'Весенняя';
DELETE FROM sales WHERE title = 'Весенняя';
```
```text
ERROR:  update or delete on table "sales" violates foreign key constraint "products_sale_id_fkey" on table "products"
DETAIL:  Key (id)=(...) is still referenced from table "products".
```
5. Отрицательный остаток:
```sql
INSERT INTO products (sale_id, title, stock)
SELECT id, 'Наушники', -1 FROM sales WHERE title = 'Весенняя';
```
```text
ERROR:  new row for relation "products" violates check constraint "products_stock_non_negative"
DETAIL:  Failing row contains (..., Наушники, -1, ...).
```
