#!/usr/bin/env python3
"""百万字级长书的角色表：归属统计 + 证据卡 + 批量音色描述。

不读整本正文做角色定稿。先从正文里抽出高频说话人，按台词量排序；再按
章节分层采样每个角色的台词和声音/外貌旁白，做成证据卡；最后每批十几个
角色一次调用写音色描述。适合百万到千万字、单章 2000-3000 字的网文。

生产版把统计换成归属结果的聚合；这里的正则抽取是没跑全书归属时的兜底。
"""

from __future__ import annotations

import argparse
import collections
import hashlib
import json
import math
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))

from analyze_openai import openai_chat  # noqa: E402
from mimo_tts import load_env, use_text_profile  # noqa: E402
from tts_eval import (  # noqa: E402
    PRONOUNS,
    base_voice_description,
    clean_performance_hints,
    load_chapters,
    normalize_name,
    normalize_role,
    parse_content,
)
from tts_spans import quote_ranges  # noqa: E402

DEFAULT_TOP = 40
DEFAULT_BATCH = 14
DEFAULT_EVIDENCE_CHARS = 4200
QUOTE_LIMIT = 200
CLUE_LIMIT = 120

VERBS = (
    "说道|问道|答道|笑道|喊道|叫道|开口道|开口|低声道|轻声道|沉声道|淡淡道|冷声道|"
    "说|道|问|答|喊|叫|骂|嘟囔|嘀咕|喃喃|冷哼|苦笑"
)
SPEECH_VERB = re.compile(VERBS)
POST_SPEECH = re.compile(r"\s*([\u4e00-\u9fa5]{2,4})[^，。！？\n“”]{0,10}(?:" + VERBS + r")")
ADVERB_TAIL = re.compile(
    r"(?:淡淡|缓缓|轻轻|冷冷|低声|轻声|沉声|冷声|柔声|厉声|笑着|冷笑|苦笑|连忙|急忙|"
    r"认真|继续|解释|开口|大声|小声|高声)+$"
)

BAD_CHARS = set(
    "不知没要想会能可是有在就也还又才只更最很太都再已正刚曾未别莫勿无非否"
    "谁哪怎什这那如若虽但因为所被让把给对向从跟和与却倒便即则于得呢吧啊哦呀嘛哈嗯唉喂的"
    "他她我你它"
)
# 对白邻接段开头的二字词（轻小说候选发现路径），见 collect_name_counts
NEIGHBOUR_HEAD_RE = re.compile(r"^([\u4e00-\u9fa5]{2})")
PREFIX_STOP = set("着到了的地得又便就也还才只正在从对向给被把将让和与跟问看朝冲见")
NOISE_SUFFIX = set("说道问答喊叫笑哭叹气味地着转接言而吼口释声复充续")
SURNAMES = set(
    "赵钱孙李周吴郑王冯陈褚卫蒋沈韩杨朱秦尤许何吕施张孔曹严华金魏陶姜戚谢邹喻柏水窦章"
    "云苏潘葛奚范彭郎鲁韦昌马苗凤花方俞任袁柳酆鲍史唐费廉岑薛雷贺倪汤滕殷罗毕郝邬安常"
    "乐于时傅皮卞齐康伍余元卜顾孟平黄和穆萧尹姚邵湛汪祁毛禹狄米贝明臧计伏成戴谈宋茅庞"
    "熊纪舒屈项祝董梁杜阮蓝闵席季麻强贾路娄危江童颜郭梅盛林刁钟徐邱骆高夏蔡田樊胡凌霍"
    "虞万支柯昝管卢莫经房裘缪干解应宗丁宣贲邓郁单杭洪包诸左石崔吉钮龚程嵇邢滑裴陆荣翁"
    "荀羊於惠甄麴家封芮羿储靳汲邴糜松井段富巫乌焦巴弓牧隗山谷车侯宓蓬全郗班仰秋仲伊宫"
    "宁仇栾暴甘钭厉戎祖武符刘景詹束龙叶幸司韶郜黎蓟薄印宿白怀蒲邰从鄂索咸籍赖卓蔺屠蒙"
    "池乔阴鬱胥能苍双闻莘党翟谭贡劳逄姬申扶堵冉宰郦雍郤璩桑桂濮牛寿通边扈燕冀郏浦尚农"
    "温别庄晏柴瞿阎充慕连茹习宦艾鱼容向古易慎戈廖庾终暨居衡步都耿满弘匡国文寇广禄阙"
    "东欧殳沃利蔚越夔隆师巩厍聂晁勾敖融冷訾辛阚那简饶空曾毋沙乜养鞠须丰巢关蒯相查后荆红"
    "游竺权逯盖益桓公楚洛"
)
STOPWORDS = set(
    """
    缓缓 淡淡 轻声 低声 大声 小声 高声 沉声 冷声 柔声 厉声 连忙 急忙 赶忙 赶紧 赶快
    索性 直接 继续 解释 询问 反问 回答 安慰 叹气 冷哼 苦笑 笑道 同时 一起 认真
    小心翼翼 一字一字 支支吾吾 压低声音 浅浅 询问 追问 补充 开口 说道 问道 答道
    声音 语气 嘴角 眼神 目光 脸色 表情 心中 心里 暗自 忽然 突然 顿时 随即 当即
    终于 依然 仍旧 仍然 果然 竟然 居然 当然 自然 显然 似乎 好像 仿佛 大概 也许
    听到 听了 一直 看清 讨论 留下
    或许 只能 只好 不得不 忍不住 不由 不禁 下意识 一边 一面 这时 那时 此时 此刻
    当天 最后 首先 然后 接着 于是 所以 但是 可是 不过 而且 并且 因为 如果 虽然
    除非 只要 只有 无论 不管 即使 哪怕 与其 不如 而是 不是 就是 还是 也是 都是
    只是 真是 好似 如何 怎么 什么 为什么 这样 那样 这些 那些 他们 她们 我们 你们
    它们 众人 大家 有人 旁人 对方 两人 三人 一人 那人 这人 男人 女人 少年 少女
    老者 老头 保镖 医生 护士 老师 学生 警察 士兵 服务员 店主 老板 司机 管家 女仆
    妈妈 爸爸 哥哥 姐姐 弟弟 妹妹 爷爷 奶奶 叔叔 阿姨
    侍女 侍卫 语声 话音 半晌 片刻 沉默 点头 摇头 皱眉 抬头 低头 回头 转身 伸手
    一把 一眼 一声 一句 之后 之前 起来 出来 过来 下来 上来 回来 进去 出去 告诉
    回答 说话 说着 说完 话音 语气 声音 嗓音 嗓子 声线
    意味深长 不紧不慢 自言自语 若有所思 一字一顿 似笑非笑 哭笑不得 一本正经
    慢条斯理 漫不经心 轻描淡写 郑重其事 语重心长 小心翼翼 好意思 转而 硬着头皮
    好奇 关心 率先 忍不住 不由得 下意识 情不自 无所谓 松了口 松口气
    明明 温柔 许久 依旧 犹豫 疑惑 双手 陡然 迅速 突然 猛地 蓦地 忽地 顿时 随即
    小弟 后者 前者 对方 旁人 众人 大家 有人 某人 此人 那人 这人 女孩 女生 男孩子
    小萝莉 小家伙 小丫头 小姑娘 小女孩 少年 少女 男人 女人 老头 老太太 小家 小萝
    """.split()
)
SUFFIX_STOP = set(
    """
    缓缓 淡淡 轻声 低声 大声 小声 高声 沉声 冷声 柔声 厉声 连忙 急忙 赶忙 赶紧
    继续 解释 询问 追问 反问 认真 浅浅 笑道 苦笑 冷哼 开口 回答 补充 咬 问 说 道
    追 回 喊 叫 骂 答 询 急 笑 叹 沉默 点头 摇头 皱眉 抬头 低头 转身 伸手 看 望
    吐槽 反 继 续 补充 大声 轻声 淡淡 缓缓 解释 认真 淡
    陡然 迅速 突然 猛地 蓦地 忽地 顿时 随即 立刻 马上 干脆 沉声 低声 高声 柔声
    厉声 笑着 冷笑 慢悠悠 懒洋洋 笑嘻嘻 冷冰冰
    身边 身后 面前 对面 旁边 身上 眼中 眼里 心里 脸上 口中 手中 身前 身旁
    """.split()
)
VOICE_KEYWORDS = (
    "声音", "嗓音", "嗓子", "声线", "语气", "语调", "低声", "轻声", "沉声", "冷声",
    "厉声", "柔声", "沙哑", "嘶哑", "清脆", "清冷", "低沉", "尖细", "软糯", "甜",
    "喊", "吼", "嚎", "笑", "哭", "颤", "喘", " whisper",
)
APPEARANCE_KEYWORDS = (
    "身高", "长发", "短发", "马尾", "眸", "眼睛", "脸颊", "皮肤", "身材", "体型",
    "穿着", "裙子", "衬衫", "西装", "眼镜", "发饰", "年龄", "少女", "少年", "女人",
    "男人", "岁",
)
KEYWORDS = tuple(dict.fromkeys(VOICE_KEYWORDS + APPEARANCE_KEYWORDS))
GENDER_KEYWORDS = (
    "她", "他", "少女", "少年", "女人", "男人", "女士", "先生", "小姐", "少爷",
    "夫人", "太太", "姑娘", "小伙", "女孩", "男孩", "女性", "男性", "女声", "男声",
    "女仆", "大叔", "阿姨", "姐姐", "哥哥", "妹妹", "弟弟",
)

SYSTEM_PROMPT = """你是中文小说的有声书选角导演。下面给出每个角色的出场统计和原文证据卡。请把稳定音色、表演习惯和证据质量分开填写。

规则：
- voiceDescription 写 1 到 4 句，只描述跨场景稳定的声音：具体听感年龄、音高、音色质感、基准语速、节奏和咬字。不要写当前场景、撒娇时、哭喊时、威胁时等临时表演。
- 可以用年龄、外貌、体型线索判断声音年龄，但 voiceDescription 只写声音，不写外貌。
- 性别只能依据证据里的她/他、少女/少年、女声/男声等明确线索；线索不足时 gender 写「未知」，使用中性声音，不按职业猜性别。
- 长书角色会成长：取中后期稳定状态，早期受压迫、崩溃和极端场景不作为基准。
- 稳定反差可以写成声音特征，例如幼态声线搭配成熟、克制的节奏；不要写某一场景的癫狂、嘶吼或哭腔。
- performanceHints 写 0 到 3 条跨场景适用的说话习惯，每条不超过 30 字，例如「短句居多，句尾收得利落」。没有稳定证据就返回空数组，不摘抄当前场景情绪。
- evidenceConfidence：多处明确声音、性别或年龄证据且来源一致时填 high；台词充足但身体与声音线索较间接时填 medium；证据少、冲突或主要来自归属模型时填 low。
- 证据不足只影响 evidenceConfidence 和保守程度，不要把「证据少」写进 voiceDescription 或 performanceHints。
- 避免混响、回声、EQ、压缩等后期词和「普通」「正常」「外国」等模糊词。
- 旁白不写，旁白固定用白桦。gender 与 voiceDescription 保持一致。
- 每个角色给 1 到 3 条 sources：index 用证据卡里的章号，quote 用不超过 40 字的原文短句。
- 只输出 JSON：{"characters": [{"name", "gender", "age", "personality", "voiceDescription", "performanceHints", "evidenceConfidence", "sources": [{"index", "quote"}]}]}。"""

SCHEMA = {
    "type": "object",
    "properties": {
        "characters": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "gender": {"type": "string"},
                    "age": {"type": "string"},
                    "personality": {"type": "string"},
                    "voiceDescription": {"type": "string"},
                    "performanceHints": {
                        "type": "array",
                        "items": {"type": "string"},
                        "maxItems": 3,
                    },
                    "evidenceConfidence": {"type": "string", "enum": ["high", "medium", "low"]},
                    "sources": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "index": {"type": "integer"},
                                "quote": {"type": "string"},
                            },
                            "required": ["index", "quote"],
                            "additionalProperties": False,
                        },
                    },
                },
                "required": ["name", "voiceDescription", "performanceHints", "evidenceConfidence"],
                "additionalProperties": False,
            },
        }
    },
    "required": ["characters"],
    "additionalProperties": False,
}


TITLE_PREFIXES = set("小大老阿黑白世系典")


def name_like(name: str, seeds: set[str]) -> bool:
    if name in seeds:
        return True
    if not name:
        return False
    return name[0] in SURNAMES or name[0] in TITLE_PREFIXES


def quote_spans(text: str) -> list[tuple[int, int]]:
    """返回外层引号片段在段落中的位置（含引号）；配对算法与 tts_spans 共用。"""
    return quote_ranges(text)[0]


def strip_quotes(text: str) -> str:
    spans = quote_spans(text)
    if not spans:
        return text
    parts: list[str] = []
    cursor = 0
    for start, end in spans:
        parts.append(text[cursor:start])
        cursor = end
    parts.append(text[cursor:])
    return "".join(parts)


def load_seed_names(paths: list[Path]) -> set[str]:
    names: set[str] = set()
    for path in paths:
        files = sorted(path.glob("chapter_*.json")) if path.is_dir() else [path]
        for file in files:
            try:
                data = json.loads(file.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                continue
            for item in data.get("roster", []):
                for value in [item.get("name"), *(item.get("aliases") or [])]:
                    value = str(value or "").strip()
                    if len(value) >= 2 and value not in PRONOUNS:
                        names.add(value)
    return names


def speaker_before(text: str, position: int) -> str | None:
    """取说话动词前面的最后 2-4 个汉字，先去掉「淡淡/缓缓」这类副词尾。"""
    prefix = text[max(0, position - 24) : position]
    prefix = ADVERB_TAIL.sub("", prefix)
    match = re.search(r"([\u4e00-\u9fa5]{2,4})$", prefix)
    return match.group(1) if match else None


def build_mention_dictionary(chapters, min_count: int = 8) -> set[str]:
    """全书记一次「姓氏/称谓开头」的 2-4 字高频词，用来判断名字该取几个字。"""
    counts: collections.Counter[str] = collections.Counter()
    for chapter in chapters.values():
        for paragraph in chapter.paragraphs:
            for position, char in enumerate(paragraph):
                if char not in SURNAMES and char not in TITLE_PREFIXES:
                    continue
                for length in (2, 3):
                    token = paragraph[position : position + length]
                    if len(token) < length:
                        break
                    if any(item in BAD_CHARS for item in token):
                        continue
                    counts[token] += 1
    dictionary: set[str] = set()
    for token, count in counts.items():
        if count < min_count or token in STOPWORDS or not name_like(token, set()):
            continue
        if len(token) == 3 and counts.get(token[:2], 0) >= count * 2:
            # 「苏桃一」「钱清多」这类是名字加动作字，不是新名字
            continue
        dictionary.add(token)
    return dictionary


def leading_name(paragraph: str, known: collections.Counter, dictionary: set[str]) -> str | None:
    """段落以「名字+动作+，+引号」开头时补一个候选名。"""
    match = re.match(r"\s*([\u4e00-\u9fa5]{2,4})", paragraph)
    if not match:
        return None
    token = match.group(1)
    for length in (4, 3, 2):
        candidate = token[:length]
        if candidate in known or candidate in dictionary:
            return candidate
    candidate = token[:2]
    if (
        candidate[0] in SURNAMES
        and candidate not in STOPWORDS
        and not any(char in BAD_CHARS for char in candidate)
    ):
        return candidate
    return None


def collect_name_counts(chapters, seeds: set[str], dictionary: set[str]) -> collections.Counter:
    counts: collections.Counter[str] = collections.Counter()
    for chapter in chapters.values():
        for paragraph in chapter.paragraphs:
            for match in SPEECH_VERB.finditer(paragraph):
                rest = paragraph[match.end() : match.end() + 4]
                if not re.match(r"[：:，,]?\s*[“「]", rest):
                    continue
                name = speaker_before(paragraph, match.start())
                if name:
                    counts[name] += 1
            for match in re.finditer(r"[”」]", paragraph):
                tail = paragraph[match.end() : match.end() + 22]
                found = POST_SPEECH.match(tail)
                if found:
                    counts[found.group(1)] += 1
            for match in re.finditer(r"(?:^|[。！？\n])\s*([\u4e00-\u9fa5]{2,4})[：:]\s*[“「]", paragraph):
                token = match.group(1)
                if (
                    token[0] in SURNAMES
                    and token not in STOPWORDS
                    and not any(char in BAD_CHARS for char in token)
                ):
                    counts[token] += 1

    for chapter in chapters.values():
        for paragraph in chapter.paragraphs:
            if not quote_spans(paragraph):
                continue
            lead = leading_name(paragraph, counts, dictionary)
            if lead:
                counts[lead] += 1

    # 轻小说排版：对白独立成段、说话人名字出现在邻接段开头（雪莉、蕾雅这类
    # 音译名没有中文姓氏，姓氏词典与「名字+动词」结构都够不着）。名字靠
    # 「对白邻接段开头反复出现的二字词」发现；台词归属交给 attribute_book
    # 既有的 last_speaker 机制（名字段 → 纯对白段沿用）。
    #
    # 名字长度用「下一字符恒定性」判别，纯结构规则：完整二字名（雪莉）后面
    # 跟的动作/助词各不相同；更长名被截出的前缀（米莉→米莉亚、典狱→典狱长）
    # 后面永远跟同一个字——下一字符集合恰好一个就把它并进名字，贪心延伸
    # 到四字为止；集合发散则按二字名计数。
    adjacency: collections.Counter[str] = collections.Counter()
    followups: dict[str, set[str]] = collections.defaultdict(set)
    for chapter in chapters.values():
        paragraphs = chapter.paragraphs
        for position, paragraph in enumerate(paragraphs):
            if not quote_spans(paragraph):
                continue
            for neighbour in (
                paragraphs[position - 1] if position > 0 else None,
                paragraphs[position + 1] if position + 1 < len(paragraphs) else None,
            ):
                if not neighbour or quote_spans(neighbour):
                    continue
                match = NEIGHBOUR_HEAD_RE.match(neighbour)
                if not match:
                    continue
                token = match.group(1)
                adjacency[token] += 1
                for length in (2, 3):
                    if len(neighbour) > length:
                        followups[neighbour[:length]].add(neighbour[length])
    discovered: set[str] = set()
    for token, count in adjacency.items():
        name = token
        while len(name) < 4:
            next_chars = followups.get(name)
            if not next_chars or len(next_chars) != 1:
                break
            name += next(iter(next_chars))
        if (
            count >= 3
            and name not in PRONOUNS
            and name not in STOPWORDS
            and not any(char in BAD_CHARS for char in name)
        ):
            counts[name] += count
            discovered.add(name)

    for name in seeds:
        counts[name] = max(counts[name], 3)

    filtered: collections.Counter[str] = collections.Counter()
    for name, count in counts.items():
        if len(name) < 2 or len(name) > 4 or name in PRONOUNS or name in STOPWORDS:
            continue
        if not name_like(name, seeds | discovered):
            continue
        if any(char in BAD_CHARS for char in name):
            continue
        if count < 3:
            continue
        filtered[name] = count

    for name in list(filtered):
        for cut in (2, 3):
            prefix = name[:cut]
            if prefix != name and prefix in filtered and name[cut:] in SUFFIX_STOP:
                filtered[prefix] += filtered.pop(name)
                break

    # 合并粘连的前缀噪声：着池小橙、到池小橙
    for name in sorted(filtered, key=len, reverse=True):
        if name not in filtered:
            continue
        for cut in (1, 2):
            head, rest = name[:cut], name[cut:]
            if head in PREFIX_STOP and rest in filtered and len(rest) >= 2:
                filtered[rest] += filtered.pop(name)
                break

    # 丢掉「继续说」「叹了口气」这类动词/副词碎片
    for name in list(filtered):
        if name in seeds or len(name) < 2:
            continue
        if name in STOPWORDS or name[-1] in NOISE_SUFFIX:
            filtered.pop(name)
    return filtered


def merge_suffix_aliases(counts: collections.Counter) -> dict[str, str]:
    """把「小橙」并到「池小橙」这类后缀简称；只在简称不构成独立高频名时合并。"""
    mapping = {name: name for name in counts}
    ordered = sorted(counts, key=len, reverse=True)
    for short in sorted(counts, key=len):
        if len(short) < 2:
            continue
        for long in ordered:
            if long != short and long.endswith(short) and counts[long] > counts[short]:
                mapping[short] = mapping.get(long, long)
                break
    return mapping


def nearest_name(spans: list[tuple[str, int, int]], quote_start: int, quote_end: int) -> str | None:
    preceding = [item for item in spans if item[2] <= quote_start]
    if preceding:
        return max(preceding, key=lambda item: item[2])[0]
    following = [item for item in spans if item[1] >= quote_end]
    if following:
        return min(following, key=lambda item: item[1])[0]
    return None


def parse_aliases(spec: str) -> dict[str, str]:
    pairs: dict[str, str] = {}
    for part in spec.split(","):
        if "=" not in part:
            continue
        alias, canonical = part.split("=", 1)
        alias, canonical = alias.strip(), canonical.strip()
        if alias and canonical and alias != canonical:
            pairs[alias] = canonical
    return pairs


def keep_sample(entry: dict, field: str, counter: str, item: dict, limit: int) -> None:
    """确定性的蓄水池抽样，让证据覆盖全书而不是只留前几条。"""
    entry[counter] += 1
    bucket = entry[field]
    if len(bucket) < limit:
        bucket.append(item)
        return
    position = ((entry[counter] * 2654435761) & 0xFFFFFFFF) % entry[counter]
    if position < limit:
        bucket[position] = item


def attribute_book(chapters, names: list[str], alias_map: dict[str, str] | None = None):
    if not names:
        return {}
    alias_map = alias_map or {}
    pattern = re.compile("|".join(sorted(map(re.escape, names), key=len, reverse=True)))
    canonical_names = sorted({alias_map.get(name, name) for name in names})
    stats: dict[str, dict] = {
        name: {
            "name": name,
            "turns": 0,
            "mentions": 0,
            "chapters": set(),
            "first": None,
            "last": None,
            "quotes": [],
            "quoteSeen": 0,
            "clues": [],
            "clueSeen": 0,
            "genderClues": [],
            "genderSeen": 0,
        }
        for name in canonical_names
    }
    chapter_order = sorted(chapters)
    for index in chapter_order:
        chapter = chapters[index]
        last_speaker: str | None = None
        for paragraph in chapter.paragraphs:
            spans = [
                (alias_map.get(match.group(0), match.group(0)), match.start(), match.end())
                for match in pattern.finditer(paragraph)
            ]
            names_here: list[str] = []
            for name, _, _ in spans:
                if name not in names_here:
                    names_here.append(name)
                stats[name]["mentions"] += 1
                stats[name]["chapters"].add(index)
                if stats[name]["first"] is None:
                    stats[name]["first"] = index
                stats[name]["last"] = index

            for name in names_here:
                if any(keyword in paragraph for keyword in KEYWORDS):
                    keep_sample(
                        stats[name],
                        "clues",
                        "clueSeen",
                        {"index": index, "text": paragraph},
                        CLUE_LIMIT,
                    )
                if any(keyword in paragraph for keyword in GENDER_KEYWORDS):
                    keep_sample(
                        stats[name],
                        "genderClues",
                        "genderSeen",
                        {"index": index, "text": paragraph},
                        12,
                    )

            quotes = quote_spans(paragraph)
            if not quotes:
                if len(names_here) == 1:
                    last_speaker = names_here[0]
                continue

            only_quotes = not strip_quotes(paragraph).strip("，。！？：；、 \n\r\t")
            for quote_start, quote_end in quotes:
                speaker = nearest_name(spans, quote_start, quote_end)
                if speaker is None and only_quotes:
                    speaker = last_speaker
                if speaker is None:
                    continue
                stats[speaker]["turns"] += 1
                inner = paragraph[quote_start + 1 : max(quote_start + 1, quote_end - 1)].strip()
                if 4 <= len(inner) <= 120:
                    keep_sample(
                        stats[speaker],
                        "quotes",
                        "quoteSeen",
                        {"index": index, "text": inner},
                        QUOTE_LIMIT,
                    )
            if only_quotes and spans:
                last_speaker = nearest_name(spans, quotes[-1][0], quotes[-1][1]) or last_speaker

    for entry in stats.values():
        entry["chapterCount"] = len(entry.pop("chapters"))
        entry.pop("quoteSeen", None)
        entry.pop("clueSeen", None)
        entry.pop("genderSeen", None)
    return stats


def pick_evenly(items: list, limit: int) -> list:
    if len(items) <= limit:
        return items
    if limit <= 1:
        return items[:1]
    step = (len(items) - 1) / (limit - 1)
    return [items[round(position * step)] for position in range(limit)]


def evidence_text(entry: dict, limit: int) -> str:
    quotes = pick_evenly(sorted(entry["quotes"], key=lambda item: item["index"]), 10)
    clues = pick_evenly(sorted(entry["clues"], key=lambda item: item["index"]), 8)
    gender_clues = pick_evenly(sorted(entry.get("genderClues") or [], key=lambda item: item["index"]), 3)
    lines = [
        f"### {entry['name']}",
        f"台词 {entry['turns']} 次，出场 {entry['chapterCount']} 章，首次第 {entry['first']} 章，最近第 {entry['last']} 章。",
    ]
    if entry.get("seed"):
        seed = entry["seed"]
        lines.append("【归属模型角色信息（仍需用原文证据核对）】")
        lines.append(
            f"性别：{seed.get('gender') or '未知'}；年龄：{seed.get('age') or '未知'}；"
            f"性格：{seed.get('personality') or '未知'}。"
        )
        if seed.get("aliases"):
            lines.append("别名：" + "、".join(seed["aliases"]))
    if quotes:
        lines.append("【台词样本】")
        for quote in quotes:
            lines.append(f"第 {quote['index']} 章：{quote['text']}")
    if clues:
        lines.append("【旁白线索】")
        for clue in clues:
            text = clue["text"]
            if len(text) > 160:
                position = text.find(entry["name"])
                start = max(0, position - 60)
                text = text[start : start + 160]
            lines.append(f"第 {clue['index']} 章：{text}")
    if gender_clues:
        lines.append("【性别线索】")
        for clue in gender_clues:
            text = clue["text"]
            if len(text) > 160:
                position = text.find(entry["name"])
                start = max(0, position - 60)
                text = text[start : start + 160]
            lines.append(f"第 {clue['index']} 章：{text}")
    value = "\n".join(lines)
    return value[:limit]


def describe_batch(
    base_url: str,
    api_key: str,
    model: str,
    book_name: str,
    batch: list[dict],
    max_tokens: int,
    timeout: int,
    allow_private: bool = False,
    response_cache: str = "readwrite",
) -> dict:
    cards = "\n\n".join(evidence_text(entry, DEFAULT_EVIDENCE_CHARS) for entry in batch)
    user = "\n".join(
        [
            f"【书名】{book_name}",
            "【任务】为下面每个角色写音色描述。只依据证据卡，不要编造。",
            "",
            cards,
        ]
    )
    messages = [
        {"role": "system", "content": SYSTEM_PROMPT},
        {"role": "user", "content": user},
    ]
    response = openai_chat(
        base_url,
        api_key,
        model,
        messages,
        max_tokens,
        timeout,
        schema=SCHEMA,
        temperature=0.3,
        allow_private=allow_private,
        response_cache=response_cache,
    )
    payload = parse_content(response["content"])
    return {
        "characters": payload.get("characters") or [],
        "prompt_tokens": response.get("prompt_tokens"),
        "completion_tokens": response.get("completion_tokens"),
        "cached_tokens": response.get("cached_tokens"),
        "response_cache_hit": response.get("response_cache_hit", False),
        "mode": response.get("mode"),
    }


def expand_plan_paths(source: str) -> list[Path]:
    paths: list[Path] = []
    for part in (item.strip() for item in source.split(",")):
        if not part:
            continue
        path = Path(part)
        if path.is_dir():
            paths.extend(sorted(path.glob("chapter_*.json")))
        elif path.is_file():
            paths.append(path)
    return paths


def cast_version(characters: list[dict]) -> str:
    raw = json.dumps(characters, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()[:20]


def write_cast_markdown(path: Path, payload: dict) -> None:
    lines = [
        f"# {payload.get('book', '小说')} 角色音色描述",
        "",
        f"模型：`{payload.get('model', '')}`；角色表版本：`{payload.get('castVersion', '')}`",
        "",
    ]
    for item in payload.get("characters", []):
        lines.append(f"## {item.get('name', '')}")
        if item.get("turns") is not None:
            lines.append(
                f"台词 {item.get('turns', 0)} 次，出场 {item.get('chapterCount', 0)} 章"
                f"（第 {item.get('first')}-{item.get('last')} 章）"
            )
        if item.get("aliases"):
            lines.append("别名：" + "、".join(item["aliases"]))
        lines.append(
            f"ID：`{item.get('id', '')}`；描述版本：`{item.get('descriptionVersion', '')}`；"
            f"证据置信度：{item.get('evidenceConfidence', 'low')}"
        )
        lines.append(base_voice_description(item) or "未返回")
        hints = clean_performance_hints(item.get("performanceHints"))
        if hints:
            lines.append("稳定表演提示：" + "；".join(hints))
        for source in (item.get("sources") or [])[:3]:
            lines.append(
                f"- 来源：第 {source.get('index')} 章，{str(source.get('quote') or '')[:80]}"
            )
        lines.append("")
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def collect_incremental_candidates(
    plan_paths: list[Path], chapters: dict, characters: list[dict]
) -> dict:
    existing = {str(item.get("name") or ""): item for item in characters if item.get("name")}
    base_aliases: dict[str, str] = {}
    for name, item in existing.items():
        for value in [name, *(item.get("aliases") or [])]:
            normalized = normalize_name(str(value))
            if normalized:
                base_aliases[normalized] = name
    counts: collections.Counter[str] = collections.Counter()
    quotes: dict[str, list[dict]] = collections.defaultdict(list)
    seeds: dict[str, dict] = {}
    source_chapters: set[int] = set()
    for path in plan_paths:
        plan = json.loads(path.read_text(encoding="utf-8"))
        number = int(plan.get("chapter"))
        source_chapters.add(number)
        roster = {
            str(item.get("name")): item
            for item in plan.get("roster", [])
            if isinstance(item, dict) and item.get("name")
        }
        plan_aliases: dict[str, str] = {}
        for name, item in roster.items():
            for value in [name, *(item.get("aliases") or [])]:
                normalized = normalize_name(str(value))
                if normalized:
                    plan_aliases[normalized] = name
        for segment in plan.get("segments", []):
            if segment.get("kind") != "对话":
                continue
            raw_name = str(segment.get("speaker") or "").strip()
            if not raw_name or raw_name in PRONOUNS or raw_name == "系统":
                continue
            normalized = normalize_name(raw_name)
            name = base_aliases.get(normalized) or plan_aliases.get(normalized) or raw_name
            current = existing.get(name)
            if current is not None and base_voice_description(current):
                continue
            counts[name] += 1
            seed = roster.get(raw_name) or roster.get(name)
            if isinstance(seed, dict):
                seeds.setdefault(
                    name,
                    {
                        "aliases": [str(alias) for alias in seed.get("aliases") or []],
                        "gender": str(seed.get("gender") or "未知"),
                        "age": str(seed.get("age") or "未知"),
                        "personality": str(seed.get("personality") or ""),
                    },
                )
            chapter = chapters.get(number)
            index = int(segment.get("i", -1))
            if chapter is None or not 0 <= index < len(chapter.paragraphs):
                continue
            text = chapter.paragraphs[index].strip()
            if text and len(quotes[name]) < 12:
                quotes[name].append({"index": number, "text": text[:160]})
    return {
        "counts": counts,
        "quotes": quotes,
        "seeds": seeds,
        "sourceChapters": sorted(source_chapters),
    }


def update_cast_from_plans(args: argparse.Namespace, chapters: dict) -> int:
    base_path = Path(args.base_cast)
    base = json.loads(base_path.read_text(encoding="utf-8"))
    original = [
        normalize_role(item, Path(args.book).stem)
        for item in base.get("characters", [])
        if isinstance(item, dict)
    ]
    # 手动锁定的角色跳过增量更新：不重新生成描述，只允许手动编辑
    locked_names = {item["name"] for item in original if item.get("locked")}
    paths = expand_plan_paths(args.update_from_plans)
    if not paths:
        print("找不到用于增量更新的 chapter_*.json", file=sys.stderr)
        return 2
    candidates = collect_incremental_candidates(paths, chapters, original)
    selected = [
        name
        for name, count in sorted(candidates["counts"].items(), key=lambda item: (-item[1], item[0]))
        if count >= max(1, args.update_min_turns) and name not in locked_names
    ]
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "update-candidates.json").write_text(
        json.dumps(
            {
                "sourceChapters": candidates["sourceChapters"],
                "candidates": [
                    {
                        "name": name,
                        "dialogueSegments": candidates["counts"][name],
                        "seed": candidates["seeds"].get(name, {}),
                    }
                    for name in selected
                ],
            },
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    if not selected:
        print("没有需要新增或补全描述的角色")
    if args.stats_only:
        print(f"增量候选：{out_dir / 'update-candidates.json'}")
        return 0

    stats_by_name: dict[str, dict] = {}
    if selected:
        alias_map: dict[str, str] = {}
        all_names: list[str] = []
        base_aliases = {
            normalize_name(str(value))
            for item in original
            for value in [item.get("name"), *(item.get("aliases") or [])]
            if value
        }
        for name in selected:
            names = [name, *(candidates["seeds"].get(name, {}).get("aliases") or [])]
            for value in names:
                value = str(value).strip()
                if not value or value in all_names:
                    continue
                if normalize_name(value) in base_aliases and value != name:
                    continue
                all_names.append(value)
                alias_map[value] = name
        stats_by_name = attribute_book(chapters, sorted(all_names), alias_map)
    selected_entries: list[dict] = []
    for name in selected:
        entry = stats_by_name.get(name)
        if entry is None:
            continue
        entry["seed"] = candidates["seeds"].get(name, {})
        combined = list(entry.get("quotes") or [])
        seen = {(item.get("index"), item.get("text")) for item in combined}
        for item in candidates["quotes"].get(name, []):
            key = (item.get("index"), item.get("text"))
            if key not in seen:
                combined.append(item)
                seen.add(key)
        entry["quotes"] = combined
        selected_entries.append(entry)

    env = use_text_profile(load_env(Path(args.env)), "complex") if selected_entries else {}
    api_key = env.get("TTS_TEXT_ACTIVE_API_KEY", "").strip()
    base_url = env.get("TTS_TEXT_ACTIVE_BASE_URL", "").strip()
    if selected_entries and (not api_key or not base_url):
        print("TTS_TEXT_ACTIVE_API_KEY 或 TTS_TEXT_ACTIVE_BASE_URL 为空", file=sys.stderr)
        return 2
    result = {"characters": []}
    if selected_entries:
        result = describe_batch(
            base_url,
            api_key,
            args.model,
            Path(args.book).stem,
            selected_entries,
            args.max_tokens,
            args.timeout,
            allow_private=args.allow_private,
            response_cache=args.response_cache,
        )
    entries_by_name = {entry["name"]: entry for entry in selected_entries}
    existing_ids = {str(item.get("name") or ""): str(item.get("id") or "") for item in original}
    updates: dict[str, dict] = {}
    for item in result.get("characters") or []:
        if not isinstance(item, dict):
            continue
        name = str(item.get("name") or "").strip()
        description = base_voice_description(item)
        if name not in entries_by_name or not description:
            continue
        entry = entries_by_name[name]
        seed = candidates["seeds"].get(name, {})
        updates[name] = normalize_role(
            {
                "id": existing_ids.get(name, ""),
                "name": name,
                "aliases": seed.get("aliases") or [],
                "gender": str(item.get("gender") or seed.get("gender") or "未知"),
                "age": str(item.get("age") or seed.get("age") or "未知"),
                "personality": str(item.get("personality") or seed.get("personality") or ""),
                "voiceDescription": description,
                "performanceHints": clean_performance_hints(item.get("performanceHints")),
                "evidenceConfidence": str(item.get("evidenceConfidence") or "low"),
                "sources": item.get("sources") or [],
                "turns": entry.get("turns") or candidates["counts"][name],
                "chapterCount": entry.get("chapterCount") or len(candidates["sourceChapters"]),
                "first": entry.get("first") or min(candidates["sourceChapters"]),
                "last": entry.get("last") or max(candidates["sourceChapters"]),
            },
            Path(args.book).stem,
        )

    existing_names = {str(item.get("name") or "") for item in original}
    merged: list[dict] = []
    filled: list[str] = []
    for item in original:
        name = str(item.get("name") or "")
        if name in updates:
            merged.append({**item, **updates[name]})
            filled.append(name)
        else:
            merged.append(item)
    added: list[str] = []
    for name in selected:
        if name not in existing_names and name in updates:
            merged.append(updates[name])
            added.append(name)
    missing = [name for name in selected if name not in updates]
    # 锁定角色与手动指定预设音色的角色由用户维护，无描述不算缺漏；
    # presetVoice 角色没有音色描述也能正常合成（tts_spans 走预设分支）
    missing = sorted(
        set(missing)
        | {
            item["name"]
            for item in merged
            if not item.get("locked")
            and not item.get("presetVoice")
            and not base_voice_description(item)
        }
    )
    payload = {
        **base,
        "model": base.get("model") or args.model,
        "book": base.get("book") or Path(args.book).stem,
        "characters": merged,
        "castVersion": cast_version(merged),
        "missing": missing,
        "gate": {
            "status": "failed" if missing else "passed",
            "issues": [{"type": "missingCharacters", "names": missing}] if missing else [],
        },
        "update": {
            "updatedAt": datetime.now().isoformat(timespec="seconds"),
            "model": args.model,
            "sourceChapters": candidates["sourceChapters"],
            "added": added,
            "filled": filled,
            "missing": missing,
            "cachedTokens": result.get("cached_tokens"),
            "responseCacheHit": result.get("response_cache_hit", False),
        },
        "updateUsage": {
            "promptTokens": result.get("prompt_tokens") or 0,
            "completionTokens": result.get("completion_tokens") or 0,
        },
    }
    target = out_dir / "descriptions.json"
    if base_path.resolve() == target.resolve():
        (out_dir / "descriptions.previous.json").write_bytes(base_path.read_bytes())
    target.write_text(json.dumps(payload, ensure_ascii=False, indent=2), encoding="utf-8")
    write_cast_markdown(out_dir / "descriptions.md", payload)
    print(f"新增 {len(added)}，补全 {len(filled)}，未返回 {len(missing)}：{target}")
    return 0 if not missing else 1


def main() -> int:
    parser = argparse.ArgumentParser(description="百万字长书的角色表（统计 + 证据卡 + 批量描述）")
    parser.add_argument("--book", required=True)
    parser.add_argument("--seed-plans", default="", help="可选：已有的归属结果目录，用来补充角色名")
    parser.add_argument("--update-from-plans", default="", help="增量模式：从归属结果发现新增角色")
    parser.add_argument("--base-cast", default="", help="增量模式：现有 descriptions.json")
    parser.add_argument("--update-min-turns", type=int, default=1, help="新增角色至少有多少个对话段才生成描述")
    parser.add_argument("--aliases", default="", help="手工别名，格式 别名=正式名,别名2=正式名2")
    parser.add_argument("--top", type=int, default=DEFAULT_TOP, help="只处理台词量前 N 个角色")
    parser.add_argument("--min-turns", type=int, default=12, help="少于此台词量的角色不生成独立音色")
    parser.add_argument("--batch-size", type=int, default=DEFAULT_BATCH)
    parser.add_argument("--out", default=str(Path(__file__).parent / "book-cast"))
    parser.add_argument("--env", default=str(Path(__file__).parent / ".env"))
    parser.add_argument("--model", default="")
    parser.add_argument("--allow-private", action="store_true", help="允许访问 HTTP/私网 文本模型网关")
    parser.add_argument("--response-cache", choices=["readwrite", "refresh", "off"], default="readwrite")
    parser.add_argument("--max-tokens", type=int, default=16384)
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument("--stats-only", action="store_true", help="只跑统计与证据卡，不调用模型")
    args = parser.parse_args()
    if not args.model.strip() and not args.stats_only:
        print("--model 必须显式配置", file=sys.stderr)
        return 2

    chapters = load_chapters(Path(args.book))
    if args.update_from_plans:
        if not args.base_cast:
            print("--update-from-plans 需要同时给 --base-cast", file=sys.stderr)
            return 2
        return update_cast_from_plans(args, chapters)
    seeds = load_seed_names([Path(item) for item in args.seed_plans.split(",") if item.strip()])
    dictionary = build_mention_dictionary(chapters)
    counts = collect_name_counts(chapters, seeds, dictionary)
    explicit = parse_aliases(args.aliases)
    for alias in explicit:
        counts[alias] = max(counts.get(alias, 0), 3)
    if not counts:
        print(
            "没有抽取到候选角色；请检查章节正文，或用 --seed-plans / --aliases 提供角色名",
            file=sys.stderr,
        )
        return 2
    mapping = merge_suffix_aliases(counts)
    alias_map = {name: mapping.get(name, name) for name in counts}
    alias_map.update(explicit)
    canonical = {alias_map.get(name, name) for name in counts}
    stats = attribute_book(chapters, sorted(counts), alias_map)
    ranked = sorted(stats.values(), key=lambda item: (-item["turns"], -item["mentions"]))
    positive = [entry for entry in ranked if entry["turns"] > 0]
    pool = [entry for entry in positive if entry["turns"] >= args.min_turns] or positive[:1]
    selected = pool[: max(1, args.top)]

    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    total_turns = sum(entry["turns"] for entry in positive)
    for entry in ranked[:80]:
        entry["aliasCount"] = counts.get(entry["name"], 0)

    print(f"章节 {len(chapters)}，候选名 {len(counts)}，合并后 {len(canonical)}，有台词 {len(positive)}")
    print(f"台词片段合计 {total_turns}，前 {len(selected)} 个角色占 {sum(e['turns'] for e in selected) / max(1, total_turns):.0%}")
    for position, entry in enumerate(selected, 1):
        print(
            f"{position:>3}. {entry['name']:<6} 台词 {entry['turns']:>5}  出场 {entry['chapterCount']:>4} 章"
            f"  第 {entry['first']}-{entry['last']} 章"
        )

    stats_payload = {
        "book": Path(args.book).stem,
        "chapters": len(chapters),
        "candidates": len(counts),
        "canonical": len(canonical),
        "totalTurns": total_turns,
        "characters": [
            {
                "name": entry["name"],
                "turns": entry["turns"],
                "mentions": entry["mentions"],
                "chapterCount": entry["chapterCount"],
                "first": entry["first"],
                "last": entry["last"],
            }
            for entry in ranked
            if entry["turns"] > 0
        ],
    }
    (out_dir / "stats.json").write_text(json.dumps(stats_payload, ensure_ascii=False, indent=2), encoding="utf-8")
    lines = [
        f"# {Path(args.book).stem} 角色统计",
        "",
        f"章节 {len(chapters)}，候选名 {len(counts)}，合并后 {len(canonical)}，有台词 {len(positive)}；"
        f"台词片段 {total_turns}，前 {len(selected)} 个占 {sum(e['turns'] for e in selected) / max(1, total_turns):.0%}。",
        "",
        "| # | 角色 | 台词 | 出场章数 | 首次 | 最近 |",
        "|---|---|---|---|---|---|",
    ]
    for position, entry in enumerate(selected, 1):
        lines.append(
            f"| {position} | {entry['name']} | {entry['turns']} | {entry['chapterCount']} | {entry['first']} | {entry['last']} |"
        )
    (out_dir / "stats.md").write_text("\n".join(lines) + "\n", encoding="utf-8")

    (out_dir / "evidence.json").write_text(
        json.dumps(
            [
                {
                    "name": entry["name"],
                    "turns": entry["turns"],
                    "mentions": entry["mentions"],
                    "chapterCount": entry["chapterCount"],
                    "first": entry["first"],
                    "last": entry["last"],
                    "card": evidence_text(entry, DEFAULT_EVIDENCE_CHARS * 2),
                }
                for entry in selected
            ],
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    print(f"统计与证据卡：{out_dir / 'stats.md'}")
    if args.stats_only:
        return 0

    env = use_text_profile(load_env(Path(args.env)), "complex")
    api_key = env.get("TTS_TEXT_ACTIVE_API_KEY", "").strip()
    base_url = env.get("TTS_TEXT_ACTIVE_BASE_URL", "").strip()
    if not api_key or not base_url:
        print("TTS_TEXT_ACTIVE_API_KEY 或 TTS_TEXT_ACTIVE_BASE_URL 为空", file=sys.stderr)
        return 2

    described: list[dict] = []
    usage_prompt = 0
    usage_completion = 0
    batch_size = max(1, args.batch_size)
    total_batches = math.ceil(len(selected) / batch_size)
    for number in range(1, total_batches + 1):
        batch = selected[(number - 1) * batch_size : number * batch_size]
        print(f"[批次 {number}/{total_batches}] {len(batch)} 个角色")
        result = describe_batch(
            base_url,
            api_key,
            args.model,
            Path(args.book).stem,
            batch,
            args.max_tokens,
            args.timeout,
            allow_private=args.allow_private,
            response_cache=args.response_cache,
        )
        described.extend(result["characters"])
        usage_prompt += result.get("prompt_tokens") or 0
        usage_completion += result.get("completion_tokens") or 0
        print(
            f"  完成 {len(result['characters'])} 个，输入 {result.get('prompt_tokens') or 0} token，"
            f"模式 {result.get('mode')}"
        )

    stats_by_name = {entry["name"]: entry for entry in selected}
    cleaned: list[dict] = []
    for item in described:
        if not isinstance(item, dict):
            continue
        name = str(item.get("name") or "").strip()
        if name not in stats_by_name:
            continue
        cleaned.append(
            normalize_role(
                {
                    "name": name,
                    "gender": str(item.get("gender") or "未知"),
                    "age": str(item.get("age") or "未知"),
                    "personality": str(item.get("personality") or ""),
                    "voiceDescription": base_voice_description(item),
                    "performanceHints": clean_performance_hints(item.get("performanceHints")),
                    "evidenceConfidence": str(item.get("evidenceConfidence") or "low"),
                    "sources": item.get("sources") or [],
                    "turns": stats_by_name[name]["turns"],
                    "chapterCount": stats_by_name[name]["chapterCount"],
                    "first": stats_by_name[name]["first"],
                    "last": stats_by_name[name]["last"],
                },
                Path(args.book).stem,
            )
        )
    cleaned.sort(key=lambda item: -item["turns"])
    available = {item["name"] for item in cleaned if base_voice_description(item)}
    missing = [entry["name"] for entry in selected if entry["name"] not in available]
    payload = {
        "model": args.model,
        "book": Path(args.book).stem,
        "characters": cleaned,
        "castVersion": cast_version(cleaned),
        "missing": missing,
        "gate": {
            "status": "failed" if missing else "passed",
            "issues": [{"type": "missingCharacters", "names": missing}] if missing else [],
        },
        "usage": {"promptTokens": usage_prompt, "completionTokens": usage_completion},
    }
    (out_dir / "descriptions.json").write_text(
        json.dumps(payload, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    write_cast_markdown(out_dir / "descriptions.md", payload)
    print(f"完成：{len(cleaned)} 个角色，输入 {usage_prompt} token，输出 {usage_completion} token")
    print(f"结果：{out_dir / 'descriptions.md'}")
    return 0 if not missing else 1


if __name__ == "__main__":
    raise SystemExit(main())
