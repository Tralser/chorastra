//! The words of a question and of a file, made comparable: without accents, endings or the common ones, and with a small
//! dictionary for questions in Spanish about code in English.

use std::collections::HashSet;
use std::sync::LazyLock;

use crate::text::fold;

/// How much of a word counts. What follows is mostly its ending.
const ROOT: usize = 5;
/// What a translated word is worth next to one that the user wrote.
const TRANSLATED: f64 = 0.8;

static COMMON: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "algo and antes any are aqui asi but como con cosa cosas cual cuales cuando de del desde does donde each el ella ellos en entre era \
     esa ese eso esta estan estas este esto estos false fin for from fue get gusta had haga hago has hasta hay have how into its las let \
     los mas mis misma mismo muy necesito new none not nos null only otra otro para pero pone por porque pub que queda quien quiero \
     return same self ser siempre sin sobre solo some son str sus tambien tener tengo that the then there this tiene true una unas uno \
     unos use value var vez was were what when where which who why will with you"
        .split_whitespace()
        .collect()
});

/// Each Spanish word with what it may be called in code.
static DICTIONARY: LazyLock<Vec<(String, Vec<&str>)>> = LazyLock::new(|| {
    let entries = include_str!("../../assets/words_es_en.tsv").lines().map(|line| {
        let mut words = line.split(['\t', ' ']);
        (fold(words.next().unwrap_or_default()), words.collect())
    });
    entries.collect()
});

/// Words of three letters or more. `readFile` and `read_file` are two.
fn words(text: &str) -> Vec<String> {
    let mut apart = String::with_capacity(text.len() + 16);
    let mut was_small = false;
    for ch in text.chars() {
        if was_small && ch.is_uppercase() {
            apart.push(' ');
        }
        was_small = ch.is_lowercase();
        apart.push(ch);
    }
    let folded = fold(&apart);
    let words = folded.split(|ch: char| !ch.is_alphanumeric()).filter(|word| word.len() >= 3 && !COMMON.contains(word));
    words.map(str::to_owned).collect()
}

fn root(word: &str) -> String {
    word.chars().take(ROOT).collect()
}

/// The roots of a text, as many times as they are in it.
pub fn roots(text: &str) -> Vec<String> {
    words(text).iter().map(|word| root(word)).collect()
}

/// A word of a question with everything that means the same, and how much each form is worth.
pub type Wanted = Vec<(String, f64)>;

/// What a question asks for, a word at a time.
pub fn question(text: &str) -> Vec<Wanted> {
    let mut seen = HashSet::new();
    let mut out: Vec<Wanted> = Vec::new();
    for word in words(text) {
        if !seen.insert(root(&word)) {
            continue;
        }
        let mut forms = vec![(root(&word), 1.0)];
        for other in translated(&word) {
            let other = root(&fold(other));
            if !forms.iter().any(|(form, _)| *form == other) {
                forms.push((other, TRANSLATED));
            }
        }
        out.push(forms);
    }
    out
}

/// Whether a question may be about a folder as a whole.
pub fn is_general(text: &str) -> bool {
    const WHOLE: [&str; 14] = [
        "project",
        "proyecto",
        "folder",
        "carpeta",
        "repo",
        "repository",
        "repositorio",
        "codebase",
        "app",
        "application",
        "aplicacion",
        "program",
        "programa",
        "software",
    ];
    words(text).iter().any(|word| WHOLE.contains(&word.as_str()))
}

/// The words of the dictionary that a word may be a form of, in the other language.
fn translated(word: &str) -> Vec<&'static str> {
    // A stressed vowel may change: `cuenta` is a form of `contar`, and `cierra` of `cerrar`.
    let changed = [("ue", "o"), ("ie", "e"), ("ue", "u")].into_iter().filter(|(from, _)| word.contains(from));
    let forms: Vec<String> = std::iter::once(word.to_owned()).chain(changed.map(|(from, to)| word.replacen(from, to, 1))).collect();
    let (mut best, mut out) = (0, Vec::new());
    for form in &forms {
        for (known, others) in DICTIONARY.iter() {
            let score = likeness(form, known);
            if score > best {
                (best, out) = (score, Vec::new());
            }
            if score > 0 && score == best {
                out.extend(others);
            }
        }
    }
    if out.is_empty() {
        out.extend(DICTIONARY.iter().filter(|(_, others)| others.contains(&word)).map(|(known, _)| known.as_str()));
    }
    out
}

/// How much two words share from their start, when what is left of both can be an ending.
fn likeness(one: &str, other: &str) -> usize {
    let (long, short) = (one.chars().count().max(other.chars().count()), one.chars().count().min(other.chars().count()));
    let shared = one.chars().zip(other.chars()).take_while(|(a, b)| a == b).count();
    let is_near = shared >= 3 && long - shared <= 4 && shared * 10 >= short * 6 && (shared > 3 || long <= 5);
    if is_near { (shared * 20).saturating_sub(long + short - 2 * shared) } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_code_are_read_as_words() {
        assert_eq!(roots("readFile, un Árbol y HTTP_port de la app"), ["read", "file", "arbol", "http", "port", "app"]);
    }

    #[test]
    fn a_question_in_spanish_finds_code_in_english() {
        for (word, expected) in [
            ("suena", "sound"),
            ("comprueban", "check"),
            ("borrado", "delete"),
            ("cierra", "close"),
            ("imágenes", "image"),
            ("contraseñas", "password"),
            ("cuentas", "account"),
            ("backup", "copia"),
        ] {
            let word = fold(word);
            assert!(translated(&word).contains(&expected), "{word}: {:?}", translated(&word));
        }
        assert!(translated("zapato").is_empty());
        assert_eq!(question("¿Los botones?"), [vec![("boton".to_owned(), 1.0), ("butto".to_owned(), 0.8)]]);
    }
}
