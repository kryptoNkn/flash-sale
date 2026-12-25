# Модель данных и ER-диаграмма

Сверено с [13 миграциями](../migrations/) и текущими обработчиками на 25 декабря 2026 года. Ниже описана фактическая схема из восьми предметных таблиц; служебная таблица SQLx `_sqlx_migrations` в ER не включена. Редактируемая версия — [diagram.drawio](diagram.drawio).

## Связи и поля

Все показанные поля имеют `NOT NULL`, включая первичные ключи. `NOT NULL` запрещает SQL NULL, но само по себе не запрещает пустую строку. `PK` означает первичный ключ, `FK` — внешний, `UK` — уникальность одного поля. Составные ограничения отдельно указаны под диаграммой.

```mermaid
erDiagram
    USERS {
        uuid id PK
        text username
        text email UK
        text role
        text hash_password
        timestamptz created_at
        timestamptz updated_at
    }
    SALES {
        uuid id PK
        text title
        timestamptz starts_at
        timestamptz ends_at
        timestamptz created_at
    }
    PRODUCTS {
        uuid id PK
        uuid sale_id FK
        uuid seller_id FK
        text title
        int stock
        timestamptz created_at
    }
    SKU {
        uuid id PK
        uuid product_id FK
        numeric price
    }
    WAREHOUSES {
        uuid id PK
        text name
    }
    STOCK {
        uuid sku_id PK, FK
        uuid warehouse_id PK, FK
        int available_quantity
    }
    ORDERS {
        uuid id PK
        uuid customer_id FK
        text idempotency_key
        text request_hash
        numeric total_price
        timestamptz created_at
    }
    ORDER_ITEMS {
        uuid id PK
        uuid order_id FK
        uuid sku_id FK
        uuid warehouse_id FK
        int quantity
        numeric unit_price
        text title
    }
    USERS ||--o{ PRODUCTS : seller_id
    SALES ||--o{ PRODUCTS : sale_id
    PRODUCTS ||--o{ SKU : product_id
    SKU ||--o{ STOCK : sku_id
    WAREHOUSES ||--o{ STOCK : warehouse_id
    USERS ||--o{ ORDERS : customer_id
    ORDERS ||--o{ ORDER_ITEMS : order_id
    SKU ||--o{ ORDER_ITEMS : sku_id
    WAREHOUSES ||--o{ ORDER_ITEMS : warehouse_id
```

Каждый дочерний объект ссылается на одного родителя; у родителя может быть ноль или много дочерних строк. У заказа наличие хотя бы одной позиции обеспечивает приложение вместе с транзакцией: один FK этого не гарантирует.

- В stock нет отдельного `id`. Первичный ключ — **(sku_id, warehouse_id)**. Один артикул на одном складе имеет одну строку остатка.
- В orders действует **UNIQUE (customer_id, idempotency_key)**. Ни customer_id, ни ключ по отдельности уникальными не являются.
- `order_items.sku_id` и `warehouse_id` — два самостоятельных FK. Составного FK из order_items в stock нет.
- В products нет `is_active`; в orders нет `status`; таблиц платежей, резервов и предложений акции нет.

## Назначение таблиц

| Таблица | Роль |
|---|---|
| users | Учётная запись, email, роль и Argon2-хеш пароля |
| sales | Интервал акции и название; отдельной цены акции нет |
| products | Товар одного продавца в одной акции; title и прежнее поле stock |
| sku | Вариант товара с текущей ценой; собственного названия и количества нет |
| warehouses | Склад с названием |
| stock | Доступное количество SKU на конкретном складе, источник остатка для покупки |
| orders | Покупатель, ключ повтора, канонический состав запроса, итоговая стоимость и время |
| order_items | Купленные SKU/склад/количество, исторические цена и название |

Товар связан с одной акцией через products.sale_id. Отдельная сущность sale_offers не реализована: для участия того же логического товара в другой акции создаётся другая строка товара с её SKU. Приложение не предоставляет переноса товара между акциями.

`products.stock` по-прежнему записывается при создании товара и читается каталогом. Покупки и корректировки склада меняют только stock.available_quantity. Автоматического переноса/синхронизации этих значений нет. Поэтому products.stock нельзя использовать как достоверный текущий остаток SKU.

## Ограничения БД и приложения

| Ограничение | Где обеспечивается |
|---|---|
| Уникальный users.email | UNIQUE в БД; нормализация email выполняется приложением |
| Роль customer/seller/admin | CHECK в БД |
| ends_at > starts_at | CHECK в БД и валидация создания акции |
| products.stock >= 0 | CHECK в БД и валидация создания товара |
| sku.price, order_items.unit_price, orders.total_price >= 0 | CHECK в БД |
| stock.available_quantity >= 0 | CHECK в БД; покупка также использует условный UPDATE |
| order_items.quantity > 0 | CHECK в БД и валидация запроса |
| Продавец товара имеет роль seller | Проверка создания товара в приложении; FK проверяет только существование users |
| Покупатель заказа имеет роль customer | Авторизация обработчика по JWT; FK не проверяет роль |
| Минимум одна позиция, отсутствие повторов SKU/склад | Валидация приложения, не UNIQUE/CHECK таблиц |
| total_price = сумма quantity × unit_price | Расчёт приложения и одна транзакция, не межтабличный CHECK |
| Списание остатка, заказ и позиции сохраняются вместе | Одна SQLx-транзакция |
| Акция активна при покупке | SQL-проверка обработчика внутри транзакции |

Все девять FK используют `ON DELETE RESTRICT`. Нельзя удалить родителя, пока на него есть ссылки, даже если доступный остаток равен нулю. Отдельного механизма снятия товара с продажи пока нет. Схема не запрещает произвольные изменения исторических полей вручную через SQL; HTTP-операций редактирования оформленного заказа нет.

Миграции добавляют products.seller_id сначала nullable, затем NOT NULL. Они не заполняют владельцев старых товаров. Перед обновлением непустой старой БД данные нужно подготовить отдельно; переписывать уже применённую миграцию нельзя.

## Деньги, время и история

Цены и суммы имеют PostgreSQL NUMERIC без заданных precision/scale; приложение использует rust_decimal::Decimal. Контракт проекта считает суммы в рублях, но отдельного поля валюты и SQL-правила «ровно два знака» нет. Диапазон Decimal уже произвольного NUMERIC, поэтому данные вне диапазона клиента могут вызвать ошибку чтения.

При покупке unit_price копируется из sku.price, title — из products.title. total_price сохраняется вместе с позициями. История читает эти сохранённые значения и не подставляет текущую цену/название. Поле orders.request_hash фактически содержит каноническую текстовую строку состава запроса, а не криптографический хеш.

Временные поля имеют TIMESTAMPTZ. created_at в sales/products/orders/users и users.updated_at получают DEFAULT now(). Триггера автоматического обновления users.updated_at нет. UUID id по умолчанию создаёт gen_random_uuid(); stock использует пару внешних ключей вместо отдельного UUID.

Активность покупки проверяется как starts_at <= now() < ends_at. Отдельного статуса акции нет. При стандартном READ COMMITTED цены/названия копируются по мере чтения позиций, а не из единого снимка всего каталога на момент начала заказа.

## Фактические индексы

Все индексы текущих миграций — B-tree. PK и UNIQUE автоматически создают свои индексы: восемь первичных ключей, уникальный email и уникальная пара покупатель/ключ. Дополнительные индексы:

| Имя | Поля | Применение |
|---|---|---|
| products_sale_id_idx | sale_id | JOIN товаров с акцией, поиск зависимостей |
| products_seller_id_idx | seller_id | Поиск товаров продавца, проверки ссылок |
| sku_product_id_idx | product_id | Связь SKU с товаром |
| stock_warehouse_id_idx | warehouse_id | Поиск остатков по складу; PK начинается с sku_id |
| order_items_order_id_idx | order_id | Получить позиции заказа одним запросом |
| order_items_sku_id_idx | sku_id | Поиск зависимых позиций SKU |
| order_items_warehouse_id_idx | warehouse_id | Поиск зависимых позиций склада |
| sales_active_idx | starts_at, ends_at | Фильтрация интервала активности; эффективность зависит от данных и плана |
| orders_customer_created_at_id_idx | customer_id, created_at DESC, id DESC | Собственная история и продолжение по курсору |

FK автоматически не создаёт индекс на дочерних колонках. Отдельный индекс stock(sku_id) не нужен для поиска по левому префиксу существующего PK. Отдельный orders(customer_id) также не обязателен при имеющихся составных индексах.

B-tree подходит равенству, диапазону и упорядоченному обходу. Hash мог бы обслужить отдельное равенство, но не заменяет используемые составные индексы, диапазоны и сортировку. Hash-индексы не добавлены ради демонстрации.

Экспериментальный покрывающий индекс products(sale_id) INCLUDE(id, created_at, title, stock) не принят и отсутствует в миграциях. Сравнение чтения, записи и размеров сохранено в [нагрузочной документации](../load/README.md).

## Проверка и развитие

Источником схемы остаются миграции, а не рисунок. При изменении таблиц вместе обновляются этот документ, [diagram.drawio](diagram.drawio), [архитектура](architecture.md) и контракты API. Правила транзакции и ограничения чтения описаны в архитектуре; следующие изменения модели — в [roadmap](../../ROADMAP.md).
