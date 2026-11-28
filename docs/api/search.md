# 书籍搜索 API

书籍搜索、发现页、书架与可用书源查询接口。所有响应均包裹为统一结构：`{ "isSuccess": boolean, "data": any, "errorMsg": string }`。

## 书籍的身份键：`bookId`

**`bookId`（字符串，形如 `book_<n>`）是书籍的身份键**，由后端在书籍首次登记时分配，**不随换源变化**；`bookUrl` / `origin`（书源 URL）只是数据字段。搜索/发现结果**产出即登记**：响应里每条都带 `bookId` + `bookSourceId`，后续详情、目录、正文、评论等请求一律只认 `bookId`。书架、搜索结果与详情响应里的 `Book` / `SearchBook` 对象都带这两个字段。

## 搜索书籍

```text
GET /reader3/searchBook
```

查询参数：

| 参数           | 类型   | 必填 | 说明           |
| -------------- | ------ | ---- | -------------- |
| `key`          | string | 是   | 搜索关键词     |
| `page`         | number | 否   | 页码，默认 1   |
| `bookSourceId` | number | 是   | 指定书源 ID    |

响应（每条结果产出即登记，带 `bookId` 与 `bookSourceId`）：

```json
{
  "isSuccess": true,
  "data": [
    {
      "name": "书名",
      "author": "作者",
      "bookId": "book_12",
      "bookSourceId": 3,
      "coverUrl": "https://...",
      "bookUrl": "https://...",
      "intro": "简介",
      "kind": "玄幻",
      "wordCount": "100万字",
      "lastChapter": "最新章节",
      "origin": "书源URL"
    }
  ],
  "errorMsg": ""
}
```

也可使用 `POST /reader3/searchBook`，参数放在请求体（JSON 或 form-urlencoded）。

## 多书源搜索

```text
GET /reader3/searchBookMulti
```

查询参数：

| 参数              | 类型     | 必填 | 说明             |
| ----------------- | -------- | ---- | ---------------- |
| `key`             | string   | 是   | 搜索关键词       |
| `page`            | number   | 否   | 页码，默认 1     |
| `bookSourceIds`   | number[] | 否   | 指定多个书源 ID  |
| `bookSourceGroup` | string   | 否   | 按分组筛选书源   |

跨多书源搜索并按书名+作者合并结果（合并条目的 `bookSourceIds` 汇出所有命中的书源 ID）。

## 缓存内全文搜索

> **v1**：`GET /v1/books/{bookId}/cache-search?q=&limit=`（problem+json；`q` 1..=100 字符、`limit` 1..=200 缺省 50；响应不含 `chapterUrl`，前端只消费 `chapterIndex`）。旧 `/reader3` 路径继续兼容。

```text
GET /reader3/searchCachedContent
```

在**已缓存的章节正文**里检索关键词（可再生缓存数据，不触发任何上游请求）。与上面的
`searchBook*` 完全无关——那些是向书源发起远程搜书，这条是「在已下载的内容里找词」。
本地书走另一套存储（`data/local_books`），不在检索范围。

查询参数（也可 `POST`，JSON 或 form-urlencoded）：

| 参数         | 类型   | 必填 | 说明                                       |
| ------------ | ------ | ---- | ------------------------------------------ |
| `bookId`     | string | 是   | 书籍 ID                                    |
| `query`      | string | 是   | 纯文本子串（大小写不敏感），最长 100 字符  |
| `maxResults` | number | 否   | 命中章节数上限，默认 50，最大 200          |

响应：命中按章聚合，每章最多 3 条上下文摘要；已编辑章节读编辑版内容（与阅读器显示一致），对应命中的 `edited` 为 `true`。`coverage` 如实标注检索覆盖面
（只有缓存过的章节参与，阅读进度没走到/没手动缓存的章节不在其内）：

```json
{
  "isSuccess": true,
  "data": {
    "results": [
      {
        "chapterIndex": 2,
        "chapterTitle": "第三章",
        "chapterUrl": "https://...",
        "snippets": ["…命中词前后约 40 字符的上下文…"],
        "edited": false
      }
    ],
    "cachedChapters": 12,
    "totalChapters": 120,
    "truncated": false
  },
  "errorMsg": ""
}
```

`truncated: true` 表示没有扫完全书：命中达到上限、或超出检索资源预算（5000 章 / 50MB / 10 秒，章节按剩余预算限量读入），后面可能还有结果。

## 全书内容搜索（书源全文检索优先）

> **v1**：`GET /v1/books/{bookId}/content-search?q=&limit=&cursor=`（problem+json；`q` 1..=100 字符、`limit` 1..=200 缺省 50、`cursor` 取上一页的 `nextCursor`）。旧 `/reader3` 没有对应路径。

阅读器「全书」搜索走这个接口：书源声明了 `ruleSearchContent` 时**优先请求书源的
全文检索接口**（覆盖全书，不要求已缓存）；书源失败（网络、非 2xx、响应顶层
`isSuccess: false`）按 100ms 起的指数退避重试 **5 次**，仍失败才回退到上面的
缓存检索，并在响应里明确提示。

**分页加载，不截断**：响应带 `hasMore` / `nextCursor`，客户端把 `nextCursor`
回传到 `cursor` 继续取下一页并追加到列表（与评论「加载更多」同一交互）。
书源模式由书源的 `nextOffset` 翻页，缓存模式按有效版本清单的扫描下标翻页；
`hasMore=false` 表示到底。回退到缓存时结果集整体替换（`fallback=true`），
游标重新从缓存第 0 页开始。

响应：

```json
{
  "source": "bookSource",
  "results": [
    {
      "chapterIndex": 2,
      "chapterTitle": "第三章",
      "snippets": ["…命中词前后约 40 字符的上下文…"],
      "edited": false
    }
  ],
  "totalMatches": 7006,
  "hasMore": true,
  "nextCursor": "50",
  "fallback": false,
  "cachedChapters": 0,
  "totalChapters": 120
}
```

| 字段             | 说明                                                                                         |
| ---------------- | -------------------------------------------------------------------------------------------- |
| `source`         | `bookSource`：结果来自书源检索；`cache`：来自本地缓存检索（书源不支持或已回退）             |
| `totalMatches`   | 书源报告的命中总数（通常是片段数）；缓存来源时省略                                            |
| `hasMore`        | 还有下一页：把 `nextCursor` 回传到 `cursor` 继续加载                                          |
| `nextCursor`     | 下一页游标（不透明字符串）；`hasMore=false` 时省略                                            |
| `fallback`       | 书源检索失败、回退到了缓存检索（此时 `source=cache`，前端应替换结果集）                       |
| `notice`         | 回退原因的用户可读提示；未回退时省略                                                          |
| `cachedChapters` / `totalChapters` | 仅缓存来源有意义：本页参与检索的已缓存章节数 / 目录章节总数                 |

书源命中按章节地址（其次章节标题）映射回目录 `chapterIndex`，映射不到的命中
会被丢弃；书源返回空列表是成功（全书确实没有该词），不触发回退。`limit` 是
每页期望的命中章节数；书源按片段数返回，实际返回的章节数可能略多，本页不截断。

## 发现页

```text
GET /reader3/exploreBook
```

查询参数：

| 参数           | 类型   | 必填 | 说明           |
| -------------- | ------ | ---- | -------------- |
| `bookSourceId` | number | 是   | 书源 ID        |
| `ruleFindUrl`  | string | 是   | 发现页请求规则 |
| `page`         | number | 否   | 页码，默认 1   |

也可使用 `POST /reader3/exploreBook`。响应与搜索同构：每条结果产出即登记，带 `bookId` + `bookSourceId`。

## 获取书籍详情

```text
GET /reader3/getBookInfo
```

查询参数：

| 参数      | 类型   | 必填 | 说明                            |
| --------- | ------ | ---- | ------------------------------- |
| `bookId`  | string | 是   | 书籍 ID（搜索/发现结果里下发）  |
| `refresh` | number | 否   | 非 0 时绕过详情缓存强制抓取上游 |

详情结果按 `bookId` 缓存 1 小时（`refresh=1` 强刷；saveBook 与换源路径始终直抓上游），命中缓存时不产生上游请求。

响应：

```json
{
  "isSuccess": true,
  "data": {
    "name": "书名",
    "author": "作者",
    "bookId": "book_12",
    "bookSourceId": 3,
    "bookUrl": "https://...",
    "origin": "书源URL",
    "coverUrl": "https://...",
    "intro": "书籍简介",
    "kind": "分类",
    "wordCount": "字数",
    "latestChapterTitle": "最新章节",
    "tocUrl": "目录页URL"
  },
  "errorMsg": ""
}
```

也可使用 `POST /reader3/getBookInfo`。

## 获取目录

```text
GET /reader3/getChapterList
```

查询参数：

| 参数      | 类型   | 必填 | 说明                |
| --------- | ------ | ---- | ------------------- |
| `bookId`  | string | 是   | 书籍 ID             |
| `refresh` | number | 否   | 非 0 时强制刷新缓存 |

请求头 `If-None-Match`（可选）：上次响应返回的 ETag（宽松比较：逗号分隔列表、
`W/` 弱前缀、`*` 均可命中）。命中时返回 **304** 空 body，客户端复用本地缓存。

目录结果按 `bookId` 缓存 1 小时（`refresh=1` 强刷），过期后重新抓取并整份覆盖。

响应：

- `200`：目录未变或客户端未带可命中的 `If-None-Match`。
- `304`：目录与 `If-None-Match` 一致，body 为空。
- 两种响应都带 `ETag`（章节列表内容的 md5 强验证器，`"<hex>"` 格式）与
  `Cache-Control: private, no-cache`（允许浏览器私有缓存，但每次使用前必须再验证）。
  目录内容变化（章节增删、标题/URL 变化）必然产生新 ETag。

```json
{
  "isSuccess": true,
  "data": [
    {
      "title": "第一章 xxx",
      "url": "https://...",
      "index": 0
    }
  ],
  "errorMsg": ""
}
```

也可使用 `POST /reader3/getChapterList`。前端固定走 GET：浏览器依据响应 ETag 自动携带
`If-None-Match` 重验证，命中 304 直接复用本地缓存（其上前端还有 60 秒会话内缓存与
同书在途去重，`refresh=1` 绕过）。

## 获取书架

```text
GET /reader3/getBookshelf
```

响应：`data` 为书籍对象数组（`Book` 模型，字段为 camelCase 序列化名）：

```json
{
  "isSuccess": true,
  "data": [
    {
      "name": "书名",
      "author": "作者",
      "bookId": "book_12",
      "bookSourceId": 3,
      "bookUrl": "https://...",
      "origin": "https://书源",
      "coverUrl": "https://...",
      "tocUrl": "https://...",
      "intro": "简介",
      "kind": "分类",
      "wordCount": "字数",
      "latestChapterTitle": "最新章节",
      "totalChapterNum": 100,
      "durChapterIndex": 0,
      "durChapterPos": 50,
      "durChapterTitle": "当前阅读章节标题",
      "canUpdate": true,
      "updateTime": "2024-01-01"
    }
  ],
  "errorMsg": ""
}
```

其他可能存在的字段：`originName`、`customCoverUrl`、`charset`、`canReName`、`downloadUrls`、`lastCheckTime`、`type`、`group`、`infoHtml`、`tocHtml` 等（依据：`src/model/book.rs`）。

## 获取书架中单本书

```text
GET /reader3/getShelfBook
```

查询参数：

| 参数     | 类型   | 必填 | 说明    |
| -------- | ------ | ---- | ------- |
| `bookId` | string | 是   | 书籍 ID |

响应：`data` 为单个书籍对象（字段同上）。也可使用 `POST /reader3/getShelfBook`。

## 获取书架（含缓存信息）

```text
GET /reader3/getShelfBookWithCacheInfo
```

与 `getBookshelf` 相同，但每项书籍对象额外返回 `cachedChapterCount`（number，正文池中该书已有正文的章数；按 `chapter_url` 统计，包含已脱离当前目录的旧 URL 章节，**不是**当前目录的缓存覆盖率）。

```json
{
  "isSuccess": true,
  "data": [
    {
      "name": "书名",
      "bookId": "book_12",
      "bookUrl": "https://...",
      "cachedChapterCount": 12
    }
  ],
  "errorMsg": ""
}
```

依据：`src/api/handlers/book.rs` 的 `get_shelf_book_with_cache_info`（插入 `cachedChapterCount`）。

## 保存书籍到书架

```text
POST /reader3/saveBook
```

请求体为单个 `Book` 对象（`bookUrl` 必填，`bookSourceId` 建议带上以定位书源）。服务端先按 `bookUrl` 登记取得 `bookId`（已登记则复用），再按需补齐元数据；新入架受 `USER_BOOK_LIMIT` 上限约束（默认 2000，0 为不限），超限返回 400。响应 `data` 为保存后的书籍对象（含 `bookId` / `bookSourceId`）。

## 整架替换保存

```text
POST /reader3/saveBooks
```

> **仅供 WebDAV 恢复（`restore=true`）与「以备份为准」的全量导入使用。**
> 只调整书架顺序请用 [`POST /reader3/saveBookOrder`](#保存书架顺序)。
>
> 这条接口是 `DELETE` 后按请求重插的语义：请求体里**没带的列会被写成空**。
> 移动端 `Book` DTO 不含 `infoHtml` / `tocHtml` / `canReName` / `downloadUrls`，
> 拿它当「保存排序」的接口会静默清空这四列。

两种请求体形态：

- **裸 `Book` 数组**：**整体替换**当前书架（导入场景）。替换后总数超过 `USER_BOOK_LIMIT` 时整批拒绝。
- `{ "books": [ ... ], "restore": true }`：WebDAV 恢复场景——**清表重建书籍登记表**，尊重备份自带的 `bookId`（避免恢复后书签、AI 记忆等按 `bookId` 关联的数据失配）；恢复后会顺带清理与登记表对不上的残留 AI 记忆。

响应 `data` 为保存后的数组（各项含 `bookId`）。

## 保存书架顺序

> **v1**：`PATCH /v1/me/shelf:order`，请求体与校验语义相同，成功返回 204；值级非法（空/重复/非法 id/集合不一致）返回 422 + `/bookIds` pointer。前端拖拽/置顶已切该端点。

```text
POST /reader3/saveBookOrder
```

请求体：

```json
{ "bookIds": ["book_3", "book_1", "book_2"] }
```

语义是**只改顺序**：服务端逐条 `UPDATE shelf_books SET position = ?`，
`position` 从 1 按数组下标递增，**不读写其它任何列**
（`infoHtml` / `tocHtml` / `canReName` / `downloadUrls` / 进度 / 分组位全部原样保留）。

`bookIds` 必须是**当前书架的完整集合**，服务端按集合完全相等校验：

| 入参情况 | 结果 |
| --- | --- |
| 空数组 | 400 |
| 存在重复 id | 400 |
| 数量超过书架现有数量 | 400「提交的书籍数量（n）超过书架现有数量（m）」 |
| 集合与书架不一致（多一本/少一本/换成别的 id） | 400「书架已变化，请刷新后重试」 |
| 完全一致 | 200，`data` 为 `"success"` |

集合校验的意义：部分提交会把未提交的书挤到并列 `position`，顺序从此错乱且
无法自愈；直接拒绝并提示刷新，比写坏更安全。

`bookId` 会先归一为 canonical（`book_007` 与 `book_7` 视为同一本）；格式非法返回 400。

## 更换书籍的书源

> **v1**：`PUT /v1/books/{bookId}/source`，body `{targetBookId}`；目标与当前相同 422，目标已在书架 409，目标/当前未登记或目标无书源 404。前端详情弹窗已切 v1。

```text
POST /reader3/setBookSource
```

请求体（JSON 或 form-urlencoded；查询参数同名也可）：

| 参数           | 类型   | 必填 | 说明                                       |
| -------------- | ------ | ---- | ------------------------------------------ |
| `bookId`       | string | 是   | 当前书籍 ID                                |
| `targetBookId` | string | 是   | 换源目标：可用书源候选自己的 `bookId`      |

目标是「查找可用书源」结果里的某个候选（搜索产出即登记，因此候选自己有 `bookId`）。换源后**当前书的 `bookId` 不变**，阅读进度、书签、AI 记忆全部保留。目标已在书架时返回 **HTTP 409**（合并会让两本书共享 `bookId`，明确拒绝）。响应 `data` 为更新后的书籍对象。

## 删除书籍

```text
POST /reader3/deleteBook
POST /reader3/deleteBooks
```

请求体分别为 `{ "bookId": "book_12" }` 与 `{ "bookIds": ["book_12", "book_13"] }`。删除时级联清理该书的章节缓存、换源候选缓存、AI 记忆、书签、登记过的图片与本地书文件。单个删除时书籍不存在返回 400；批量删除响应 `data` 为 `{ "deleted": n }`。

## 上传本地 TXT 书籍

```text
POST /reader3/uploadTxtBook
```

`multipart/form-data`，字段名 `file`。文件上限 50MB，按章节正则自动切分；单请求 multipart 字段数上限 20 个（超限 400）。受 `USER_LOCAL_BOOK_LIMIT` 约束。响应 `data` 为入架后的书籍对象（含 `bookId`）。

## 上传本地 EPUB 书籍

```text
POST /reader3/uploadEpubBook
```

`multipart/form-data`，字段名 `file`。文件上限 80MB；EPUB 条目数上限 3000，解压后总体积上限 300MB（按实际解压输出计）；单请求 multipart 字段数上限 20 个（超限 400）。受 `USER_LOCAL_BOOK_LIMIT` 约束。响应 `data` 为入架后的书籍对象（含 `bookId`）。

## 多书源搜索（流式）

```text
GET /reader3/searchBookMultiSSE
```

SSE 流式多书源搜索。查询参数：`key`、`bookSourceId`（单个书源 ID）、`bookSourceGroup`、`lastIndex`、`searchSize`（默认 50）、`concurrentCount`（默认 24）。事件里的每条结果同样带 `bookId` + `bookSourceId`。

## 按书源搜索（流式）

```text
GET /reader3/searchBookSourceSSE
```

SSE 流式的按书源查找可阅读来源接口。查询参数：`bookId`、`bookSourceGroup`、`lastIndex`、`searchSize`（默认 30）、`refresh`。

## 查找可用书源

```text
GET /reader3/getAvailableBookSource
```

查询参数：

| 参数              | 类型   | 必填 | 说明                             |
| ----------------- | ------ | ---- | -------------------------------- |
| `bookId`          | string | 是   | 书籍 ID（须在书架或已登记）      |
| `refresh`         | number | 否   | 非 0 时强制刷新                  |
| `lastIndex`       | number | 否   | 分页游标                         |
| `resultLimit`     | number | 否   | 单页结果上限，默认 20，上限 100  |
| `concurrentCount` | number | 否   | 并发数，默认 8，上限 20          |

按当前书籍的书名+作者在各书源搜索同名候选。**候选每项都带自己的 `bookId` / `bookSourceId`**（产出即登记，可直接作为 `setBookSource` 的 `targetBookId`）；**当前书源不再出现在候选里**。

响应：两种形态——带 `refresh`/`resultLimit`/`lastIndex` 任一分页参数时 `data` 为 `{ "books": [ ... ], "lastIndex": 0, "hasMore": true }`；均不带时 `data` 为裸数组 `[ ... ]`（全量结果）。

也可使用 `POST /reader3/getAvailableBookSource`。

## 查找可用书源（流式）

> **v1**：`GET /v1/books/{bookId}/source-candidates/events?refresh=&lastIndex=&concurrentCount=`，事件帧不变（`message {lastIndex,hasMore,data}` + `end`）；`concurrentCount` 1..=20，越界 422；前端 EventSource 已切 v1。

```text
GET /reader3/getAvailableBookSourceSSE
```

SSE 流式版本的 `getAvailableBookSource`，查询参数相同。
