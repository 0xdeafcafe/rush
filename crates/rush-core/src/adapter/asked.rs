//! Whether a message asks for a model that runs only by name
//! (Tier::ByName). Saying the name isn't enough: "no fable" and "why are
//! you using fable" say it too. Only a sentence that reads as a plain
//! request counts, in English or Portuguese; whatever it can't place
//! doesn't, so the user says it again in plainer words. One refusal in the
//! message outweighs its requests.
//!
//! asked/yes.txt and asked/no.txt hold the phrasings it is held to.
//! Rust-only.

/// What can follow the name in a request to use it.
const AFTER: &str = "\
    not but when while entao for to on as at with in and or then please pls now here this \
    again instead today ok thanks subagent subagents agent agents helper helpers reviewer \
    because since pra para pro nisso nessa nesse nesta neste isso isto como com e ou agora \
    aqui hoje dessa desta por porque pq mesmo ai la tambem too first next once just only so \
    apenas can will should pode deve vai plan opus";
/// What stands for the work itself: "do this on it".
const HERE: &str = "\
    it this that these those them all everything isso isto esse essa esses essas ele ela \
    tudo";
const NEG: &str = "\
    no not dont doesnt didnt wont cant cannot shouldnt wouldnt couldnt isnt arent wasnt \
    never nor neither without stop stopped avoid quit nope nao nem nunca sem pare parem \
    parar evita evite evitar jamais nenhum nenhuma chega";
/// Complaints, jokes and examples: a sentence with one is no request.
const GRIPE: &str = "\
    example examples exemplo pretend imagine fired finge imagina sparingly rarely kidding \
    joking joke brincadeira brincando zoeira sarcasm lol overkill proibido forbidden \
    speaker_ hate expensive waste wasting wasted burn burning burned mistake wrong \
    accidentally insane ridiculous horrible unacceptable wtf caro carissimo odeio \
    desperdicio desperdicando gastando errado absurdo ridiculo demais too much";
/// Before the name, they make it a question, a condition or an exception.
const ASKING: &str = "\
    why how what who which when if whether unless until than except besides used using \
    usando usou usaram usado porque pq quem qual quando se como caso exceto";
/// Someone else does the wanting.
const THIRD: &str = "\
    nobody noone none ninguem they he she people everyone somebody someone everybody eles \
    ele elas ela pessoal gente";
/// What a request can open with.
const SOFT: &str = "\
    id please pls ok okay yes yeah yep sure hey hi claude agent bot man bro dude now so well \
    also alright right cool great perfect thanks actually instead just always definitely \
    here time this again go ahead lets better rather por favor agora entao tambem sim beleza \
    blz cara mano oi valeu sempre aqui ai la bora vamos melhor dessa vez isso ja";
/// Verbs that take the model itself: "use it".
const USE: &str = "\
    assign fire kick utilize utiliza poe spin bring put use run spawn start launch try pick \
    choose usa usar usem usasse roda rode rodar bota bote botar coloca coloque colocar chama \
    chame chamar escolhe escolha escolher tenta tente tentar testa teste testar spawna abre \
    lanca";
/// Verbs that give it something to do: "have it review".
const LET: &str = "mandar pedir deixar have let ask get deixa deixe manda mande pede peca";
const WANT: &str = "want need prefer like quero queria prefiro preciso gostaria";
/// Verbs that go to it: "switch to it".
const MOVE: &str = "\
    manda mande ir delegate send hand give switch change move swap go troca troque muda mude \
    passa passe vai vamos bora";
/// Work that is done "with it" or "using it".
const WORK: &str = "\
    create cria crie tenta tente review fix do write check build make test investigate \
    analyze analyse plan design refactor implement look research explore draft read debug \
    redo rewrite solve handle take open finish continue keep verify audit faz faca fazer \
    revisa revise revisar corrige corrija escreve escreva analisa analise verifica verifique \
    investiga investigue planeja refatora implementa pesquisa pesquise continua resolve \
    resolva refaz olha testa confere";
/// Work that is run "on it".
const RUNON: &str = "\
    create cria crie abre abra tenta tente run start spawn launch do put execute redo try \
    roda rode rodar bota bote coloca coloque faz faca executa manda mande refaz testa";
/// Verbs that make a "no" Portuguese for "on".
const PT: &str = "\
    abre abra tenta tente roda rode rodar bota bote botar coloca coloque colocar faz faca \
    fazer manda mande executa testa refaz quero queria pode usa usar";
/// What can stand between the verb and the name.
const GAP: &str = "\
    gpt up off in the a an o os as um uma uns claude model modelo subagent subagents \
    subagente subagentes helper helpers agent agents agente agentes ajudante reviewer \
    revisor on with com to pro pra for this that it isso isto esse essa one two another \
    outro new novo your latest both either please and or e ou plus que";
const DET: &str = "gpt the a an o os claude model modelo";
const MODELS: &str = "\
    fable opus sonnet haiku gpt astra sol luna terra gemini grok codex kimi glm deepseek \
    opuses";
/// After the name, they make it a thing about the model, or its end.
const NOUN: &str = "\
    logo docs doc tests gate checks rule rules refusal usage cost costs price prices limit \
    limits bug issue branch pr file article quota word name message policy setting ban gone \
    off out away aside down disabled banned removed blocked fora desligado bloqueado \
    removido";
/// What can follow a bare name.
const FOR: &str = "\
    for to please pls on pra para nisso nesse nessa neste nesta por this now here aqui agora \
    nisto then mesmo";
/// A sentence of only these takes the request back.
const RETRACT: &str = "\
    just only kidding joking brincadeira to brincando mentira no nope nah nao not never mind \
    nevermind dont please wait actually scratch that esquece esqueca deixa pra la cancel \
    cancela forget it melhor do sorry";

/// Whether w is one of list's words.
fn any(list: &str, w: &str) -> bool {
    !w.is_empty() && list.split_ascii_whitespace().any(|x| x == w)
}

fn number(w: &str) -> bool {
    !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit())
}

/// How a sentence takes a model it names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Says {
    Use,
    Not,
    Unsure,
}

/// A sentence's words, lower case and without accents, with "," for every
/// pause in it.
struct Sentence {
    words: Vec<String>,
    question: bool,
}

/// Whether text asks for the model said as name (others::said_as).
pub(super) fn asks(text: &str, name: &str) -> bool {
    let (mut ok, mut seen, mut held) = (false, false, false);
    for s in sentences(text, name) {
        let Some(says) = says(&s, name) else {
            let w: Vec<&str> = s
                .words
                .iter()
                .map(String::as_str)
                .filter(|w| *w != ",")
                .collect();
            let has_neg = w.iter().any(|x| any(NEG, x));
            // "Don't. Use. Fable."
            held |= has_neg
                && w.iter()
                    .all(|x| any("do dont not never stop nunca use usa", x));
            // "Use fable. Actually, no."
            if seen
                && w.iter().all(|x| any(RETRACT, x))
                && (has_neg
                    || w.iter().any(|x| {
                        any(
                            "kidding joking brincadeira brincando mentira nevermind mind \
                             scratch esquece esqueca deixa cancel cancela forget nah",
                            x,
                        )
                    }))
            {
                return false;
            }
            continue;
        };
        if says == Says::Not {
            return false;
        }
        seen = true;
        ok |= says == Says::Use;
    }
    ok && !held
}

/// How s takes the model each time it names it; None when it doesn't.
fn says(s: &Sentence, name: &str) -> Option<Says> {
    let mut all = None;
    for n in (0..s.words.len()).filter(|&i| s.words[i] == name) {
        match (says_at(s, n), all) {
            (Says::Not, _) => return Some(Says::Not),
            (Says::Use, _) => all = Some(Says::Use),
            (Says::Unsure, None) => all = Some(Says::Unsure),
            _ => {}
        }
    }
    all
}

/// How s takes the model its word n names.
fn says_at(s: &Sentence, n: usize) -> Says {
    use Says::{Not, Unsure, Use};
    let mut t: Vec<&str> = s.words.iter().map(String::as_str).collect();
    // "No, use fable" answers something else.
    if let Some(i) = t[..n].iter().position(|w| *w != ",")
        && matches!(t[i], "no" | "nao")
        && t.get(i + 1) == Some(&",")
        && i + 1 < n
    {
        t[i] = ",";
    }
    let t = t.as_slice();
    let at = |i: usize| t.get(i).copied().unwrap_or("");
    let before = &t[..n];
    // The word before the name and its articles: "to" in "to the fable".
    let p = before.iter().rposition(|w| !any(DET, w) && !number(w));
    let prep = p.map_or("", |p| before[p]);
    let prep_was = p.and_then(|p| p.checked_sub(1)).map_or("", |i| before[i]);

    // "Roda no fable" is "run it on fable".
    let pt = before.iter().any(|w| any(PT, w));
    if before.iter().enumerate().any(|(i, w)| {
        any(NEG, w) && !(*w == "no" && pt && i + 1 == n) || *w == "para" && at(i + 1) == "de"
    }) {
        return Not;
    }
    let mut a = n + 1;
    while number(at(a)) || at(a) == "model" {
        a += 1;
    }
    let next = at(a);
    let rest: Vec<&str> = t.iter().skip(a).copied().filter(|w| *w != ",").collect();
    if let (Some(first), Some(last)) = (rest.first(), rest.last()) {
        let instead = rest[1..]
            .iter()
            .find(|w| !any(DET, w))
            .copied()
            .unwrap_or("");
        if any(NEG, first) && !any(MODELS, instead)
            || any(NEG, last)
            || any("anymore mais less menos", last)
        {
            return Not;
        }
        if any(NOUN, next) {
            return Unsure;
        }
        if rest.starts_with(&["pra", "la"]) {
            return Not;
        }
    }
    if t.iter().any(|w| any(GRIPE, w))
        || before.iter().enumerate().any(|(i, w)| {
            any(THIRD, w) || any(ASKING, w) && !(matches!(*w, "using" | "usando") && Some(i) == p)
        })
        || conditional(t)
    {
        return Unsure;
    }
    if any("only so just apenas", next)
        && !any(
            "for this to pra para nisso nessa nesse dessa once",
            at(a + 1),
        )
    {
        return Unsure;
    }
    // Where the sentence begins, past "ok, now please".
    let f = t
        .iter()
        .position(|w| *w != "," && !any(SOFT, w))
        .unwrap_or(t.len());
    let head = at(f);
    let led = f == 0 || !any("this that here time isso vez", t[f - 1]);
    if led
        && any(
            "do does did are is was were am has should would will sera",
            head,
        )
        && !(head == "do" && !any("you we they i", at(f + 1)))
        || s.question && !any("can could pode poderia podemos consegue", head)
    {
        return Unsure;
    }
    // "Fable, please", "with fable".
    if (f == n || f + 1 == n && any("with com", head)) && rest.first().is_none_or(|w| any(FOR, w)) {
        return Use;
    }
    if any("from de do of than about sobre like da", prep)
        && !(prep == "de" && any("vai vamos bora ir", prep_was))
        && !(prep == "like" && any("id would", prep_was))
    {
        return Unsure;
    }
    let asked = Asked {
        t,
        n,
        head,
        f,
        prep,
        p: p.unwrap_or(0),
    };
    // "Put fable on the list" puts nothing to work.
    let listed = any("in on", next)
        && !any("this that it these those here all everything", at(a + 1))
        && before.iter().any(|w| any("put poe bota coloca", w));
    let follows = matches!(next, "" | ",") || any(AFTER, next) && !listed;
    // "Have fable stop", "I want fable gone".
    let ends = rest
        .iter()
        .take(3)
        .any(|w| any(NEG, w) || any("die gone suma sumir some morra morrer", w));
    if (0..n).any(|v| asked.by(v, follows, ends, rest.first().copied())) {
        Use
    } else {
        Unsure
    }
}

/// "Only when I ask", "if I say so", "unless": a rule, not a request.
fn conditional(t: &[&str]) -> bool {
    let when = |w: &&str| any("when if quando se", w);
    t.contains(&"unless")
        || t.windows(2).any(|w| when(&w[0]) && any("i eu", w[1]))
        || t.iter().any(when) && t.iter().any(|w| any("only apenas somente so", w))
}

/// A sentence's words up to the name, to find the verb that asks for it.
struct Asked<'a> {
    t: &'a [&'a str],
    /// The name.
    n: usize,
    /// Its first word that isn't SOFT, and where.
    head: &'a str,
    f: usize,
    /// What stands before the name and its articles, and where.
    prep: &'a str,
    p: usize,
}

impl Asked<'_> {
    /// The word back places before i, "" past the start.
    fn back(&self, i: usize, back: usize) -> &str {
        i.checked_sub(back).map_or("", |i| self.t[i])
    }

    /// Whether word v is a verb that asks for the name. follows: what comes
    /// after the name lets the request end there. ends: it is told to stop.
    fn by(&self, v: usize, follows: bool, ends: bool, next: Option<&str>) -> bool {
        let x = self.t[v];
        let before = &self.t[..self.n];
        if any(USE, x) && follows && self.gap(v) && self.starts(v) {
            return true;
        }
        if any(LET, x)
            && !ends
            && self.n - v <= 3
            && next.is_some_and(|w| !any("go be alone de quieto off out em rest", w))
            && self.gap(v)
            && self.starts(v)
        {
            return true;
        }
        if any(WANT, x) && !ends && (follows || before[v..].contains(&"que")) && self.gap(v) {
            let l = self.back(v, 1);
            if match x {
                "gostaria" => true,
                "like" => any("id would", l),
                _ => any("i eu ,", l) || l.is_empty() || any(SOFT, l),
            } {
                return true;
            }
        }
        if any(MOVE, x)
            && self.n - v <= 5
            && any("to pro pra para pelo with com de", self.prep)
            && self.starts(v)
        {
            return true;
        }
        if !any(WORK, x) && !any(RUNON, x) {
            return false;
        }
        let with = any("with com through", self.prep)
            && !any(
                "problem problems issue issues bug bugs trouble problema problemas help \
                 compare wrong",
                self.back(self.p, 1),
            )
            && !before.iter().any(|w| any("compare compara", w));
        // "Do some research on fable" is about it, "do this on fable" isn't.
        let on = any(RUNON, x)
            && any("on no in em via", self.prep)
            && self.p > v + 1
            && (!any("do put bota bote coloca coloque faz faca", x)
                || before[v..self.p].iter().any(|w| any(HERE, w)));
        (any("using usando", self.prep) || with || on) && self.starts(v)
    }

    /// Whether only what can sit between a verb and its model sits between
    /// word v and the name.
    fn gap(&self, v: usize) -> bool {
        (v + 1..self.n).all(|k| {
            let x = self.t[k];
            any(GAP, x)
                || number(x)
                || x == "no" && k == self.p
                || any(MODELS, x) && any("and or e ou plus ,", self.t[k + 1])
        })
    }

    /// Whether the verb at i is one the user tells the agent: it opens the
    /// sentence or a part of it, or follows "can you", "I want you to",
    /// "quero que você" and the like. "The docs say to use" isn't.
    fn starts(&self, i: usize) -> bool {
        let Some(j) = self.t[..i].iter().rposition(|w| !any(SOFT, w)) else {
            return true;
        };
        let (l, l2, l3) = (self.t[j], self.back(j, 1), self.back(j, 2));
        let opens = |w: &str| w.is_empty() || w == "," || any(SOFT, w);
        match l {
            "," => true,
            "can" | "could" | "should" | "may" | "must" => {
                opens(l2) || any("you we", l2) && (opens(l3) || l3 == "and")
            }
            "pode" | "poderia" | "podemos" | "podem" | "deve" | "consegue" => {
                opens(l2) || any("voce vc", l2)
            }
            "you" | "we" => any("can could", l2) && opens(l3),
            "voce" | "vc" => l2 == "que" && any(WANT, l3),
            "que" => any(WANT, l2),
            "quero" | "queria" | "prefiro" | "gostaria" | "preciso" => opens(l2) || l2 == "eu",
            "to" | "pra" | "para" => {
                l != "to" && any("e eh", l2) || l != "to" && j == 0 || self.told(j)
            }
            "said" | "disse" | "falei" => j == 0 || any("i eu ja", l2),
            "and" | "then" | "e" | "depois" => {
                self.f >= j
                    || any(WORK, self.head)
                    || any(USE, self.head)
                    || any(MOVE, self.head)
                    || any("you can could pode", self.head)
            }
            // "For the hard part use fable".
            _ => {
                any("for on in pra para nesse nessa neste nesta", self.t[0])
                    && !any("agents helpers subagents", l)
            }
        }
    }

    /// Whether the "to" at j follows the user's own want or word: "I want
    /// you to", never "the docs tell you to".
    fn told(&self, j: usize) -> bool {
        (j.saturating_sub(5)..j).any(|i| {
            let (x, l) = (self.t[i], self.back(i, 1));
            any(
                "free allowed remember pede peca lembra avisa quero queria preciso falei \
                 disse pedi",
                x,
            ) || any("want need like told said asked", x) && any("i eu id would", l)
                || any("ask tell", x) && (l.is_empty() || l == "," || any(SOFT, l))
        })
    }
}

/// w in lower case without accents. "é" alone is "eh": it isn't the "e"
/// that joins two things.
fn plain(w: &str) -> String {
    let mut out = String::with_capacity(w.len());
    for c in w.chars().flat_map(char::to_lowercase) {
        out.push(match c {
            '\u{300}'..='\u{36f}' => continue,
            'à'..='å' => 'a',
            'ç' => 'c',
            'è'..='ë' => 'e',
            'ì'..='ï' => 'i',
            'ñ' => 'n',
            'ò'..='ö' => 'o',
            'ù'..='ü' => 'u',
            c => c,
        });
    }
    if out == "e" && !w.eq_ignore_ascii_case("e") {
        out.push('h');
    }
    out
}

fn letter(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\u{300}'..='\u{36f}')
}

/// The word at i, moved past; an apostrophe within one is left out.
fn word(cs: &[char], i: &mut usize) -> String {
    let mut w = String::new();
    while let Some(&c) = cs.get(*i) {
        if letter(c) {
            w.push(c);
        } else if !matches!(c, '\'' | '\u{2019}')
            || w.is_empty()
            || !cs.get(*i + 1).is_some_and(|c| c.is_alphabetic())
        {
            break;
        }
        *i += 1;
    }
    w
}

/// text without what the user only shows: code blocks, quoted lines and
/// quoted words, but for a quoted name.
fn own_words(text: &str, name: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let prose: Vec<&str> = text.split("```").step_by(2).collect();
    for line in prose.join(" , ").lines() {
        if line.trim_start().starts_with('>') {
            continue;
        }
        let mut rest = line;
        while let Some(open) = rest.find(['"', '\u{201c}', '«', '`']) {
            let c = rest[open..].chars().next().unwrap_or('"');
            let close = match c {
                '\u{201c}' => '\u{201d}',
                '«' => '»',
                c => c,
            };
            let (head, tail) = rest.split_at(open);
            let tail = &tail[c.len_utf8()..];
            out.push_str(head);
            let Some(end) = tail.find(close) else {
                out.push(' ');
                rest = tail;
                continue;
            };
            let quoted = &tail[..end];
            let mut words = quoted
                .split(|c: char| !letter(c))
                .filter(|w| !w.is_empty())
                .map(plain)
                .peekable();
            if words.peek().is_some() && words.all(|w| w == name || any(DET, &w) || number(&w)) {
                out.push(' ');
                out.push_str(quoted);
                out.push(' ');
            } else {
                out.push_str(" , quoted , ");
            }
            rest = &tail[end + close.len_utf8()..];
        }
        out.push_str(rest);
        out.push('\n');
    }
    out
}

fn sentences(text: &str, name: &str) -> Vec<Sentence> {
    let cs: Vec<char> = own_words(text, name).chars().collect();
    let known = |w: &str| {
        w == name
            || [NEG, USE, LET, WANT, MOVE, WORK, SOFT, ASKING]
                .iter()
                .any(|k| any(k, w))
    };
    let mut out = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut end = |cur: &mut Vec<String>, question| {
        let words = std::mem::take(cur);
        if words.iter().any(|w| w != ",") {
            out.push(Sentence { words, question });
        }
    };
    let pause = || ",".to_string();
    let mut i = 0;
    while let Some(&c) = cs.get(i) {
        let was = i.checked_sub(1).map_or(' ', |i| cs[i]);
        let next = cs.get(i + 1).copied().unwrap_or(' ');
        if c == '@' {
            // A mention, and the rest of its name: "@Night Owl".
            i += 1;
            word(&cs, &mut i);
            while cs.get(i) == Some(&' ') {
                let mut j = i + 1;
                let w = word(&cs, &mut j);
                if !w.starts_with(char::is_uppercase) || known(&plain(&w)) {
                    break;
                }
                i = j;
            }
            cur.push(pause());
            continue;
        }
        if letter(c) {
            let w = plain(&word(&cs, &mut i));
            // "fable5" is said as fable.
            let bare = w.trim_end_matches(|c: char| c.is_ascii_digit());
            let whole = bare.is_empty() || w == name || bare.contains(|c: char| c.is_ascii_digit());
            cur.push(if whole { w.clone() } else { bare.to_string() });
            continue;
        }
        match c {
            // A flag: "-p".
            '-' if was.is_whitespace()
                && next.is_alphabetic()
                && !cs.get(i + 2).is_some_and(|c| letter(*c) || *c == '-') =>
            {
                i += 1;
            }
            '.' if cur.ends_with(&["e".to_string(), "g".to_string()]) => {
                cur.truncate(cur.len() - 2);
                cur.push("example".into());
            }
            // "5.2", "server.rs".
            '.' if letter(was) && letter(next) => {}
            '.' | '!' | ';' | '\n' => end(&mut cur, false),
            '?' => end(&mut cur, true),
            // "Owl: use fable" is what Owl said.
            ':' if (1..=2).contains(&cur.len())
                && !cur.iter().any(|w| {
                    w == "," || known(w) || [WORK, FOR, GAP].iter().any(|k| any(k, w))
                }) =>
            {
                cur.push("speaker_".into());
                cur.push(pause());
            }
            ',' | ':' | '(' | ')' | '[' | ']' | '\u{2013}' | '\u{2014}' => cur.push(pause()),
            '-' if next.is_whitespace() => cur.push(pause()),
            _ => {}
        }
        i += 1;
    }
    end(&mut cur, false);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> impl Iterator<Item = &str> {
        s.lines().filter(|l| !l.trim().is_empty())
    }

    /// Every phrasing in asked/yes.txt asks, none in asked/no.txt does.
    #[test]
    fn a_plain_request_asks_and_nothing_else_does() {
        let refused: Vec<&str> = lines(include_str!("asked/yes.txt"))
            .filter(|l| !asks(l, "fable"))
            .collect();
        let let_by: Vec<&str> = lines(include_str!("asked/no.txt"))
            .filter(|l| asks(l, "fable"))
            .collect();
        assert!(
            refused.is_empty() && let_by.is_empty(),
            "asks but refused: {refused:#?}\ndoesn't ask but let by: {let_by:#?}"
        );
    }

    #[test]
    fn a_whole_message_is_weighed() {
        for (text, name, want) in [
            (
                "Look at the tests.\nThen use fable for the plan.",
                "fable",
                true,
            ),
            ("use fable\n\nno, wait, don't use fable", "fable", false),
            (
                "use fable for this. Why did you use fable before?",
                "fable",
                true,
            ),
            ("> use fable\nwhat did you mean here?", "fable", false),
            ("```\nuse fable\n```\nfix this", "fable", false),
            ("e.g. use fable", "fable", false),
            ("use \"fable\" for this", "fable", true),
            ("use gpt-6-astra", "astra", true),
            ("use astra, not Fable", "astra", true),
            ("use astra, not Fable", "fable", false),
            ("use k3 for this", "k3", true),
            ("na\u{303}o usa o fable", "fable", false),
            ("", "fable", false),
        ] {
            assert_eq!(asks(text, name), want, "{text}");
        }
    }
}
