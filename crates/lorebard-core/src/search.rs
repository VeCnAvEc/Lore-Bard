//! Local full-text search: BM25 over module docs and log entries, with Russian/English
//! stemming, stem-variant and typo tolerance and a small recency boost for entries.

use crate::model::{Entry, Module, Risk, SearchHit};
use chrono::{DateTime, Utc};
use rust_stemmers::{Algorithm, Stemmer};
use std::collections::HashMap;

const K1: f32 = 1.2;
const B: f32 = 0.75;
/// Weight of a vocabulary term that shares a stem prefix with the query term (деплой / деплоя).
const VARIANT_WEIGHT: f32 = 0.6;
/// Weights of typo matches at edit distance 1 and 2.
const FUZZY_WEIGHT: [f32; 2] = [0.45, 0.3];

/// Weight of a ru↔en translation of the query term.
const SYNONYM_WEIGHT: f32 = 0.7;

/// Common dev vocabulary, so Russian queries find English docs and vice versa.
const SYNONYMS: &[(&str, &str)] = &[
    ("логин", "login"),
    ("вход", "login"),
    ("авторизация", "auth"),
    ("аутентификация", "auth"),
    ("деплой", "deploy"),
    ("выкатка", "deploy"),
    ("оплата", "payment"),
    ("платеж", "payment"),
    ("биллинг", "billing"),
    ("подписка", "subscription"),
    ("ошибка", "error"),
    ("письмо", "mail"),
    ("почта", "email"),
    ("очередь", "queue"),
    ("миграция", "migration"),
    ("кеш", "cache"),
    ("токен", "token"),
    ("пользователь", "user"),
    ("тариф", "plan"),
    ("вебхук", "webhook"),
    ("сессия", "session"),
    ("сборка", "build"),
    ("контейнер", "container"),
    ("уведомление", "notification"),
    ("лимит", "limit"),
    ("реклама", "ads"),
    ("таргетинг", "targeting"),
    ("аналитика", "analytics"),
    ("публикация", "publish"),
    ("расписание", "schedule"),
    ("админка", "admin"),
    ("бэкап", "backup"),
    ("мониторинг", "monitoring"),
    ("тест", "test"),
    ("регистрация", "register"),
    ("пароль", "password"),
];

const STOPWORDS: &[&str] = &[
    // en
    "the",
    "and",
    "for",
    "with",
    "from",
    "that",
    "this",
    "these",
    "those",
    "are",
    "was",
    "were",
    "is",
    "be",
    "been",
    "to",
    "of",
    "in",
    "on",
    "at",
    "by",
    "or",
    "an",
    "as",
    "it",
    "its",
    "if",
    "do",
    "does",
    "did",
    "not",
    "but",
    "so",
    "into",
    "when",
    "what",
    "why",
    "how",
    "which",
    "who",
    "after",
    "before",
    "has",
    "have",
    "had",
    "can",
    "will",
    "would",
    "should",
    "there",
    "then",
    "than",
    "also",
    "we",
    "you",
    "our",
    "my",
    "me",
    "i",
    // ru
    "и",
    "в",
    "во",
    "не",
    "что",
    "на",
    "с",
    "со",
    "как",
    "а",
    "то",
    "все",
    "всё",
    "так",
    "его",
    "но",
    "да",
    "к",
    "у",
    "же",
    "за",
    "бы",
    "по",
    "только",
    "ее",
    "её",
    "было",
    "вот",
    "от",
    "еще",
    "ещё",
    "нет",
    "о",
    "об",
    "из",
    "ему",
    "теперь",
    "когда",
    "даже",
    "ну",
    "ли",
    "если",
    "уже",
    "или",
    "ни",
    "быть",
    "был",
    "была",
    "были",
    "до",
    "там",
    "потом",
    "себя",
    "может",
    "они",
    "тут",
    "где",
    "есть",
    "надо",
    "для",
    "мы",
    "их",
    "чем",
    "сам",
    "чтобы",
    "чтоб",
    "без",
    "под",
    "будет",
    "тогда",
    "кто",
    "этот",
    "эта",
    "это",
    "эти",
    "этого",
    "этой",
    "того",
    "тот",
    "потому",
    "почему",
    "зачем",
    "какой",
    "какая",
    "какие",
    "здесь",
    "при",
    "после",
    "над",
    "через",
    "про",
    "перед",
    "между",
    "также",
    "тоже",
    "очень",
    "нужно",
    "можно",
    "который",
    "которая",
    "которые",
    "сделай",
    "сделать",
    // task phrasing
    "добавить",
    "добавь",
    "добавьте",
    "добавил",
    "добавлен",
    "добавлена",
    "добавлено",
    "добавлены",
    "давай",
    "хочу",
    "пусть",
    "нужен",
    "нужна",
    "please",
    "add",
    "make",
];

enum Script {
    Cyrillic,
    Latin,
    Other,
}

fn script(token: &str) -> Script {
    let (mut cyr, mut lat) = (false, false);
    for c in token.chars() {
        match c {
            'а'..='я' | 'ё' => cyr = true,
            'a'..='z' => lat = true,
            _ if c.is_ascii_digit() => return Script::Other,
            _ => {}
        }
    }
    match (cyr, lat) {
        (true, false) => Script::Cyrillic,
        (false, true) => Script::Latin,
        _ => Script::Other,
    }
}

/// Splits text into normalized, stemmed terms.
pub struct Analyzer {
    ru: Stemmer,
    en: Stemmer,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self { ru: Stemmer::create(Algorithm::Russian), en: Stemmer::create(Algorithm::English) }
    }
}

impl Analyzer {
    /// Lowercase, `ё`→`е`, split on non-alphanumerics (camelCase words also yield their parts),
    /// drop 1-char tokens and stopwords, stem by script.
    pub fn terms(&self, text: &str) -> Vec<String> {
        let mut out = vec![];
        for word in text.split(|c: char| !c.is_alphanumeric()) {
            let parts = camel_parts(word);
            if parts.len() > 1 {
                out.extend(parts.into_iter().filter_map(|p| self.term(p)));
            }
            out.extend(self.term(word));
        }
        out
    }

    fn term(&self, token: &str) -> Option<String> {
        if token.chars().count() < 2 {
            return None;
        }
        let t = token.to_lowercase().replace('ё', "е");
        if STOPWORDS.contains(&t.as_str()) {
            return None;
        }
        Some(match script(&t) {
            Script::Cyrillic => self.ru.stem(&t).into_owned(),
            Script::Latin => self.en.stem(&t).into_owned(),
            Script::Other => t,
        })
    }
}

/// `PaymentProvider` → `Payment`, `Provider`.
fn camel_parts(word: &str) -> Vec<&str> {
    let mut parts = vec![];
    let mut start = 0;
    let mut prev_lower = false;
    for (i, c) in word.char_indices() {
        if c.is_uppercase() && prev_lower {
            parts.push(&word[start..i]);
            start = i;
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
    }
    parts.push(&word[start..]);
    parts
}

/// Edit distance over chars with adjacent transpositions (optimal string alignment),
/// `None` when it exceeds `max`.
pub fn edit_distance(a: &str, b: &str, max: usize) -> Option<usize> {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let mut prev2: Vec<usize> = vec![];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 0..a.len() {
        let mut cur = vec![i + 1; b.len() + 1];
        for j in 0..b.len() {
            cur[j + 1] = (prev[j] + usize::from(a[i] != b[j])).min(prev[j + 1] + 1).min(cur[j] + 1);
            if i > 0 && j > 0 && a[i] == b[j - 1] && a[i - 1] == b[j] {
                cur[j + 1] = cur[j + 1].min(prev2[j - 1] + 1);
            }
        }
        if cur.iter().min().copied().unwrap_or(0) > max {
            return None;
        }
        prev2 = std::mem::replace(&mut prev, cur);
    }
    Some(prev[b.len()]).filter(|d| *d <= max)
}

/// `a` and `b` are forms of one word whose stems differ only in a short tail.
fn stem_variant(a: &str, b: &str) -> bool {
    let (short, long) = if a.chars().count() <= b.chars().count() { (a, b) } else { (b, a) };
    let (ls, ll) = (short.chars().count(), long.chars().count());
    ls >= 4 && ll - ls <= 2 && long.starts_with(short)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Module,
    Entry,
    Risk,
}

struct Doc {
    kind: DocKind,
    idx: usize,
    len: f32,
    date: Option<DateTime<Utc>>,
}

/// An in-memory BM25 index, cheap enough to build per call.
pub struct Index {
    analyzer: Analyzer,
    /// stem -> stems of its translations
    synonyms: HashMap<String, Vec<String>>,
    vocab: HashMap<String, usize>,
    terms: Vec<String>,
    /// term -> [(doc, weighted tf)]
    postings: Vec<Vec<(usize, f32)>>,
    docs: Vec<Doc>,
    avg_len: [f32; 3],
    newest: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct Scored {
    pub kind: DocKind,
    /// Index into the modules or entries slice the index was built from.
    pub idx: usize,
    pub score: f32,
    /// How many distinct query terms the document matched.
    pub matched: usize,
}

/// A parsed query: for each query term, the vocabulary terms it matches with their weights.
pub struct Query {
    expansions: Vec<Vec<(usize, f32)>>,
}

impl Query {
    /// Number of distinct terms in the query (stopwords and 1-char tokens are not terms).
    pub fn len(&self) -> usize {
        self.expansions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.expansions.is_empty()
    }
}

impl Index {
    pub fn build(modules: &[Module], entries: &[Entry]) -> Self {
        Self::build_all(modules, entries, &[])
    }

    pub fn build_all(modules: &[Module], entries: &[Entry], risks: &[Risk]) -> Self {
        let analyzer = Analyzer::default();
        let mut synonyms: HashMap<String, Vec<String>> = HashMap::new();
        for (ru, en) in SYNONYMS {
            let (ru, en) = (analyzer.terms(ru).concat(), analyzer.terms(en).concat());
            synonyms.entry(ru.clone()).or_default().push(en.clone());
            synonyms.entry(en).or_default().push(ru);
        }
        let mut ix = Index {
            analyzer,
            synonyms,
            vocab: HashMap::new(),
            terms: vec![],
            postings: vec![],
            docs: vec![],
            avg_len: [0.0; 3],
            newest: entries.iter().map(|e| e.meta.date).max(),
        };
        for (i, m) in modules.iter().enumerate() {
            let tags = m.meta.tags.join(" ");
            let fields =
                [(m.meta.id.as_str(), 3.0), (&m.meta.title, 3.0), (&tags, 2.5), (&m.meta.summary, 2.0), (&m.body, 1.0)];
            ix.add(DocKind::Module, i, None, &fields);
        }
        for (i, e) in entries.iter().enumerate() {
            let (mods, tags) = (e.meta.modules.join(" "), e.meta.tags.join(" "));
            let fields = [(e.meta.title.as_str(), 3.0), (&mods, 1.5), (&tags, 2.0), (&e.body, 1.0)];
            ix.add(DocKind::Entry, i, Some(e.meta.date), &fields);
        }
        for (i, r) in risks.iter().enumerate() {
            let mods = r.meta.modules.join(" ");
            let fields = [(r.meta.id.as_str(), 2.0), (&r.meta.title, 3.0), (&mods, 1.5), (&r.body, 1.0)];
            ix.add(DocKind::Risk, i, None, &fields);
        }
        for (k, kind) in [DocKind::Module, DocKind::Entry, DocKind::Risk].into_iter().enumerate() {
            let lens: Vec<f32> = ix.docs.iter().filter(|d| d.kind == kind).map(|d| d.len).collect();
            ix.avg_len[k] = if lens.is_empty() { 1.0 } else { (lens.iter().sum::<f32>() / lens.len() as f32).max(1.0) };
        }
        ix
    }

    fn add(&mut self, kind: DocKind, idx: usize, date: Option<DateTime<Utc>>, fields: &[(&str, f32)]) {
        let doc = self.docs.len();
        let mut tf: HashMap<usize, f32> = HashMap::new();
        let mut len = 0.0;
        for (text, boost) in fields {
            for t in self.analyzer.terms(text) {
                let next = self.terms.len();
                let id = *self.vocab.entry(t.clone()).or_insert(next);
                if id == next {
                    self.terms.push(t);
                    self.postings.push(vec![]);
                }
                *tf.entry(id).or_default() += boost;
                len += boost;
            }
        }
        for (t, f) in tf {
            self.postings[t].push((doc, f));
        }
        self.docs.push(Doc { kind, idx, len, date });
    }

    pub fn analyzer(&self) -> &Analyzer {
        &self.analyzer
    }

    /// Exact stem (weight 1) plus stem variants; typo matches only when the exact stem is unknown.
    pub fn parse(&self, text: &str) -> Query {
        let mut qterms = self.analyzer.terms(text);
        let mut seen = std::collections::HashSet::new();
        qterms.retain(|t| seen.insert(t.clone()));
        let expansions = qterms
            .iter()
            .map(|q| {
                let mut out: Vec<(usize, f32)> = vec![];
                if let Some(&id) = self.vocab.get(q) {
                    out.push((id, 1.0));
                }
                let exact = !out.is_empty();
                for s in self.synonyms.get(q).into_iter().flatten() {
                    if let Some(&id) = self.vocab.get(s) {
                        out.push((id, SYNONYM_WEIGHT));
                    }
                }
                let qlen = q.chars().count();
                let max_d = if qlen >= 8 { 2 } else { 1 };
                for (id, t) in self.terms.iter().enumerate() {
                    if t == q {
                        continue;
                    }
                    if stem_variant(q, t) {
                        out.push((id, VARIANT_WEIGHT));
                    } else if !exact && qlen >= 4 {
                        if let Some(d) = edit_distance(q, t, max_d).filter(|d| *d > 0) {
                            out.push((id, FUZZY_WEIGHT[d - 1]));
                        }
                    }
                }
                out
            })
            .collect();
        Query { expansions }
    }

    pub fn search(&self, query: &Query) -> Vec<Scored> {
        let n = self.docs.len() as f32;
        let qn = query.expansions.len();
        // doc -> (score, matched query terms)
        let mut acc: HashMap<usize, (f32, usize)> = HashMap::new();
        for exp in &query.expansions {
            let mut best: HashMap<usize, f32> = HashMap::new();
            for &(term, weight) in exp {
                let df = self.postings[term].len() as f32;
                let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                for &(doc, tf) in &self.postings[term] {
                    let d = &self.docs[doc];
                    let avg = self.avg_len[d.kind as usize];
                    let s = weight * idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * d.len / avg));
                    let b = best.entry(doc).or_default();
                    *b = b.max(s);
                }
            }
            for (doc, s) in best {
                let a = acc.entry(doc).or_default();
                a.0 += s;
                a.1 += 1;
            }
        }
        let mut out: Vec<Scored> = acc
            .into_iter()
            .map(|(doc, (s, matched))| {
                let d = &self.docs[doc];
                let mut score = s * matched as f32 / qn as f32;
                if let (Some(date), Some(newest)) = (d.date, self.newest) {
                    let age_days = (newest - date).num_hours().max(0) as f32 / 24.0;
                    score *= 1.0 + 0.25 * 0.5f32.powf(age_days / 120.0);
                }
                Scored { kind: d.kind, idx: d.idx, score, matched }
            })
            .collect();
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        out
    }

    /// The line of `text` matching most query terms (prose preferred over headings).
    pub fn snippet(&self, text: &str, query: &Query) -> String {
        let mut best: Option<(usize, bool, &str)> = None;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let terms = self.analyzer.terms(line);
            let ids: Vec<usize> = terms.iter().filter_map(|t| self.vocab.get(t).copied()).collect();
            let hits = query.expansions.iter().filter(|exp| exp.iter().any(|(t, _)| ids.contains(t))).count();
            if hits == 0 {
                continue;
            }
            let prose = !line.trim_start().starts_with('#');
            if best.is_none_or(|(h, p, _)| (hits, prose) > (h, p)) {
                best = Some((hits, prose, line));
            }
        }
        best.map(|(_, _, l)| truncate(l.trim(), 160)).unwrap_or_default()
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

/// Ranked hits over modules and entries; `score` is the BM25 score ×100.
pub fn search(modules: &[Module], entries: &[Entry], query: &str, limit: usize) -> Vec<SearchHit> {
    search_all(modules, entries, &[], query, limit)
}

/// [`search`] that also covers risks.
pub fn search_all(modules: &[Module], entries: &[Entry], risks: &[Risk], query: &str, limit: usize) -> Vec<SearchHit> {
    let ix = Index::build_all(modules, entries, risks);
    let q = ix.parse(query);
    ix.search(&q)
        .into_iter()
        .take(limit)
        .map(|s| {
            let score = (s.score * 100.0).round() as usize;
            match s.kind {
                DocKind::Module => {
                    let m = &modules[s.idx];
                    SearchHit {
                        kind: "module",
                        id: m.meta.id.clone(),
                        title: m.meta.title.clone(),
                        snippet: ix.snippet(&format!("{}\n{}", m.meta.summary, m.body), &q),
                        score,
                    }
                }
                DocKind::Entry => {
                    let e = &entries[s.idx];
                    SearchHit {
                        kind: "entry",
                        id: e.meta.id.clone(),
                        title: e.meta.title.clone(),
                        snippet: ix.snippet(&e.body, &q),
                        score,
                    }
                }
                DocKind::Risk => {
                    let r = &risks[s.idx];
                    SearchHit {
                        kind: "risk",
                        id: r.meta.id.clone(),
                        title: r.meta.title.clone(),
                        snippet: ix.snippet(&r.body, &q),
                        score,
                    }
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EntryMeta, ModuleMeta};

    fn module(id: &str, title: &str, body: &str) -> Module {
        Module {
            meta: ModuleMeta { id: id.into(), title: title.into(), ..Default::default() },
            body: body.into(),
            file: format!("modules/{id}.md"),
        }
    }

    fn entry(id: &str, title: &str, body: &str, date: &str) -> Entry {
        Entry {
            meta: EntryMeta {
                id: id.into(),
                date: DateTime::parse_from_rfc3339(date).unwrap().with_timezone(&Utc),
                kind: "fix".into(),
                title: title.into(),
                modules: vec![],
                agent: None,
                author: None,
                commits: vec![],
                tags: vec![],
            },
            body: body.into(),
            file: String::new(),
        }
    }

    #[test]
    fn tokenizer_normalizes_and_stems() {
        let a = Analyzer::default();
        assert_eq!(a.terms("Ёлка и ёлки"), a.terms("елка елки"));
        assert_eq!(a.terms("Платежи"), a.terms("платежей"));
        assert_eq!(a.terms("payments"), vec!["payment"]);
        assert_eq!(a.terms("billing.service.ts"), vec!["bill", "servic", "ts"]);
        assert_eq!(a.terms("PaymentProvider"), vec!["payment", "provid", "paymentprovid"]);
        // stopwords and 1-char tokens are dropped, digits are kept verbatim
        assert_eq!(a.terms("почему the a v9 и"), vec!["v9"]);
    }

    #[test]
    fn edit_distance_is_bounded() {
        assert_eq!(edit_distance("stripe", "strpe", 1), Some(1));
        assert_eq!(edit_distance("логин", "логни", 1), Some(1));
        assert_eq!(edit_distance("логин", "лгони", 1), None);
        assert_eq!(edit_distance("логин", "лгони", 2), Some(2));
        assert_eq!(edit_distance("abc", "abcdef", 2), None);
        assert!(stem_variant("депл", "депло"));
        assert!(!stem_variant("ab", "abc"));
    }

    #[test]
    fn bm25_ranks_relevant_docs_first() {
        let modules = vec![
            module("back/billing", "Billing", "Stripe checkout, оплата заказов, вебхуки Stripe."),
            module("back/auth", "Auth", "Логин, JWT, refresh-cookie."),
            module("back/common", "Common", "Shared helpers. Mentions billing once."),
        ];
        let entries = vec![
            entry(
                "e1",
                "Падал логин после деплоя",
                "## Reason\nrefresh-cookie path сломался при деплое",
                "2026-10-01T00:00:00Z",
            ),
            entry("e2", "Оплата через Stripe", "## Changes\nstripe webhook", "2026-01-01T00:00:00Z"),
        ];
        let hits = search(&modules, &entries, "оплата stripe", 10);
        let top: Vec<&str> = hits.iter().take(2).map(|h| h.id.as_str()).collect();
        assert!(top.contains(&"back/billing") && top.contains(&"e2"), "{top:?}");
        assert!(!hits.iter().any(|h| h.id == "back/auth"));

        let hits = search(&modules, &entries, "почему падал логин после деплоя", 10);
        assert_eq!(hits[0].id, "e1");
        assert!(hits[0].snippet.contains("деплое"), "{}", hits[0].snippet);

        // ru <-> en dev vocabulary
        let ids: Vec<String> = search(&modules, &entries, "login", 10).into_iter().map(|h| h.id).collect();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert!(ids.contains(&"back/auth".to_string()));

        // typo tolerance
        let hits = search(&modules, &entries, "strpie", 10);
        assert!(hits.iter().any(|h| h.id == "back/billing"));
        assert!(search(&modules, &entries, "zzzz", 10).is_empty());
    }

    #[test]
    fn newer_entries_win_ties() {
        let entries = vec![
            entry("old", "Redis timeout", "redis", "2025-01-01T00:00:00Z"),
            entry("new", "Redis timeout", "redis", "2026-01-01T00:00:00Z"),
        ];
        let hits = search(&[], &entries, "redis", 10);
        assert_eq!(hits[0].id, "new");
        assert!(hits[0].score > hits[1].score);
    }
}
