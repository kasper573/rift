use editor::views::letters::letters_of;

#[test]
fn a_clip_is_for_the_letter_its_name_says_and_the_rest_fill_what_is_free_in_order() {
    let named = |names: &[&str], free: &[char]| -> Vec<Option<char>> {
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        letters_of(&names, free)
    };

    let said = ["b.wav", "soft_a.wav", "03 - Q.flac"];
    assert_eq!(
        named(&said, &['a', 'b', 'q', 'z']),
        [Some('b'), Some('a'), Some('q')]
    );
    let unsaid = ["take 2.wav", "take 1.wav", "c.wav", "x and y.wav"];
    assert_eq!(
        named(&unsaid, &['a', 'c', 'd']),
        [Some('d'), Some('a'), Some('c'), None],
        "in the order of the names, none twice and none past the last free one"
    );
}
