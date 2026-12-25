use super::*;

#[test]
fn counted_agrees_the_noun_with_the_count() {
    assert_eq!(counted(0, "error"), "0 errors");
    assert_eq!(counted(1, "error"), "1 error");
    assert_eq!(counted(2, "stream file"), "2 stream files");
}

#[test]
fn a_clean_label_passes_through() {
    assert_eq!(file_name("MY_DISC"), "BDINFO.MY_DISC.txt");
    assert_eq!(file_name("BigBuckBunny"), "BDINFO.BigBuckBunny.txt");
    assert_eq!(file_name("Blu-Ray"), "BDINFO.Blu-Ray.txt");
    assert_eq!(file_name(""), "BDINFO..txt");
}

#[test]
fn illegal_and_control_characters_become_underscores() {
    assert_eq!(file_name(r"J:\"), "BDINFO.J__.txt");
    assert_eq!(file_name("a/b"), "BDINFO.a_b.txt");
    assert_eq!(file_name("x<y>z|?*\""), "BDINFO.x_y_z____.txt");
    assert_eq!(file_name("tab\there"), "BDINFO.tab_here.txt");
    assert_eq!(file_name(r"..\..\x"), "BDINFO..._.._x.txt");
}
