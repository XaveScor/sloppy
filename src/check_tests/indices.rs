use super::{accepts, diagnostics, rejects};

#[test]
fn collection_indices_are_zero_based_and_last_is_a_singleton() {
    for (ty, empty, one, two) in [
        ("[int64]", "[]", "[42]", "[42, 43]"),
        ("bytes", r#"b"""#, r#"b"\xff""#, r#"b"\xff\0""#),
        ("str", r#""""#, r#""x""#, r#""я""#),
    ] {
        for kind in ["Index", "LastIndex"] {
            let definition = format!("fn take(xs:{ty}, i:${kind}<xs>)->size {{ return i; }}");
            for (xs, n) in [(empty, 0), (one, 1), (two, 2)] {
                for i in 0..=n {
                    let src = format!("{definition} fn f()->size{{return take(i:{i}, xs:{xs});}}");
                    if i < n && (kind == "Index" || i + 1 == n) {
                        accepts(&src);
                    } else {
                        rejects(&src, &format!("E0101 integer out of range for ${kind}<xs>"));
                    }
                }
            }
        }
    }
}

#[test]
fn checked_indices_prove_reads_writes_and_returns() {
    accepts(
        r#"
        fn get(i:$Index<xs>, xs:[int64])->int64 { return xs[i]; }
        fn forward(items:[int64], n:$LastIndex<items>)->int64 {
            return get(xs:items, i:n);
        }
        fn guarded(xs:[int64], i:size)->int64 {
            if i >= len(xs) { return 0; }
            let j:$Index<xs>=i;
            return get(i:j, xs:xs);
        }
        fn set(items:[int64], n:size)->[int64] {
            var xs:[int64]=items;
            if n < len(xs) {
                let i:$Index<xs> = n;
                xs[i] = 1;
                xs[i] = xs[i] + 0;
            }
            return xs;
        }
        fn last(s:bytes)->$LastIndex<s> requires(len(s)>0) {
            return len(s)-1;
        }
        fn relay(data:bytes)->$LastIndex<data> requires(len(data)>0) {
            return last(data);
        }
        fn peek(data:bytes)->byte requires(len(data)>0) {
            let i:size = relay(data);
            let j:$LastIndex<data> = i;
            if data[i] == data[j] {return data[relay(data)];}
            return data[0];
        }
        fn first(s:str)->$Index<s> requires(len(s)>0) {return 0;}
        fn byte_at_start(text:str)->byte requires(len(text)>0) {return text[first(text)];}
        fn position(xs:bytes,n:$LastIndex<xs>)->bool {return n == len(xs)-1;}
        fn prefix(xs:bytes,i:$Index<xs>)->bytes {
            let copy:size = i;
            return slice(xs, 0, copy+1);
        }
        fn copy(xs:bytes,i:$LastIndex<xs>)->$LastIndex<xs> {
            let n:size = i;
            return n;
        }
        fn choice(xs:bytes)->bool {
            for i, b in xs {
                let j:$Index<xs> = i;
                if xs[j] == b {return true;}
            }
            return false;
        }
    "#,
    );
}

#[test]
fn unknown_indices_require_checks_at_the_destination() {
    for src in [
        "fn f(xs:bytes, n:size)->byte effects(panic){let i:$Index<xs> = n;return xs[i];}",
        "fn f(xs:bytes, n:size)->$Index<xs> effects(panic){return n;}",
        "fn f(xs:bytes, n:$Index<xs>)->$LastIndex<xs> effects(panic){return n;}",
        "fn f(xs:bytes, n:$Index<xs>, other:bytes)->byte effects(panic){return other[n];}",
        "fn f(xs:str, n:size)->size effects(panic){
            var i:$Index<xs>=0; if i != n {i=n;} return i;
        }",
        "fn get(xs:bytes,n:$Index<xs>)->byte{return xs[n];}
         fn f(data:bytes, n:size)->byte effects(panic){return get(n:n,xs:data);}",
        "fn last(xs:bytes,n:$LastIndex<xs>)->size{return n;}
         fn f(xs:bytes,other:bytes,n:$LastIndex<xs>)->size effects(panic){return last(xs:other,n:n);}",
        "fn f(xs:bytes)->$LastIndex<xs> effects(panic){return len(xs)-1;}",
    ] {
        accepts(src);
        assert_eq!(diagnostics(&src.replace("effects(panic)", "")), ["E0201 missing effect 'panic' in 'f'"], "{src}");
    }
}

#[test]
fn indices_expire_when_the_collection_changes() {
    for change in [
        "xs=ys;",
        "if len(ys)>0 {xs=ys;}",
        "for row in ys {xs=[row];}",
    ] {
        let src = format!(
            "fn f(data:[byte],ys:[byte],n:size)->byte {{
            var xs:[byte] = data;
            if n >= len(xs) {{return 0;}}
            let i:$Index<xs> = n;
            {change}
            return xs[i];
        }}"
        );
        rejects(&src, "missing effect 'panic'");
    }
    rejects(
        "fn f(data:[byte])->byte {
        var xs:[byte]=data;
        if len(xs)==0 {return 0;}
        let i:$LastIndex<xs> = len(xs)-1;
        xs=[];
        return xs[i];
    }",
        "E0101 index out of bounds",
    );
    rejects(
        "fn check(xs:[byte],n:$LastIndex<xs>)->size{return n;}
        fn f(data:[byte])->size{
            var xs:[byte]=data;
            if len(xs)==0 {return 0;}
            let i:$LastIndex<xs>=len(xs)-1;
            push(xs, 0);
            return check(xs:xs,n:i);
        }",
        "missing effect 'panic'",
    );
    rejects(
        "fn f(data:bytes,other:bytes)->bytes {
            var xs:bytes=data;
            if len(xs)==0 {return xs;}
            let i:$LastIndex<xs>=len(xs)-1;
            xs=other;
            let copy:size=i;
            return slice(xs,0,copy+1);
        }",
        "missing effect 'panic'",
    );
}

#[test]
fn reassignments_check_the_current_length_and_preserve_loop_bounds() {
    accepts(
        "fn back(xs:bytes)->byte requires(len(xs)>0) {
            var i:$Index<xs> = len(xs)-1;
            while i > 0 {
                if xs[i] == 0 {break;}
                i = i-1;
            }
            return xs[i];
        }
        fn resized()->size {
            var xs:bytes=\"xy\";
            var i:$LastIndex<xs>=1;
            if i > 0 {xs=\"z\"; i=0;}
            return i;
        }",
    );
    rejects(
        "fn f()->size {
            var xs:bytes=\"xy\";
            var i:$LastIndex<xs>=1;
            if i > 0 {xs=\"z\"; i=1;}
            return i;
        }",
        "E0101 integer out of range for $LastIndex<xs>",
    );
}

#[test]
fn invalid_index_declarations_and_impossible_indices_fail_statically() {
    for (src, message) in [
        ("fn f(n:$Index<bad>)->size{return n;}", "unknown collection"),
        (
            "fn f(n:size)->$LastIndex<n>{return 0;}",
            "requires a list, bytes or str",
        ),
        (
            "fn f()->size{let i:$Index<xs>=0;let xs:bytes=\"a\";return i;}",
            "unknown collection",
        ),
        (
            "fn f(xs:bytes)->$Index<xs> effects(panic){return len(xs);}",
            "E0101",
        ),
        ("fn f(xs:bytes)->$Index<xs>{return -1;}", "E0101"),
        (
            "fn f(xs:bytes,i:uint8)->$Index<xs>{return i;}",
            "expected $Index<xs>",
        ),
        (
            "fn f(xs:bytes,i:$Index<xs>)->uint64{return i;}",
            "expected uint64",
        ),
        (
            "fn f(xs:bytes,i:$Index<xs>)->size{return ~i;}",
            "fixed-width",
        ),
        ("type I=$Index<xs>;", "unknown collection"),
        ("struct S {xs:bytes,i:$Index<xs>}", "unknown collection"),
        (
            "fn f(xs:bytes)->[$Index<xs>]{return [];}",
            "cannot be list elements",
        ),
        ("fn f(xs:bytes)->$Index<len(xs)>{return 0;}", "E0001"),
        (
            "fn f(xs:bytes)->$Index<xs> effects(panic){return 1;} fn g()->size effects(panic){return f(\"\");}",
            "empty return range",
        ),
    ] {
        rejects(src, message);
    }
}

#[test]
fn search_hits_must_exclude_the_negative_sentinel() {
    accepts(
        r#"
        fn first_space(s:bytes)->bytes {
            let pos:int64=find_byte(s,' ',0);
            if pos<0 {return s;}
            let i:$Index<s>=size(pos);
            return slice(s,0,i);
        }
    "#,
    );
    for body in [
        "let i:int64=find_byte(s,'x',0);return s[i];",
        "let i:int64=find_byte(s,'x',0);if i<0 {return 0;}return s[i+1];",
        "var t:bytes=s;let i:int64=find_byte(t,'x',0);if i<0 {return 0;}t=s;return t[i];",
    ] {
        rejects(
            &format!("fn f(s:bytes)->byte {{{body}}}"),
            "missing effect 'panic'",
        );
    }
}

#[test]
fn append_preserves_indices_and_makes_the_old_end_valid() {
    accepts(
        "fn f(s:[byte],n:size)->byte {
        var xs:[byte]=s;
        if n>=len(xs) {return 0;}
        let i:$Index<xs>=n;
        let end:size=len(xs);
        push(xs, xs[i]);
        let last:$Index<xs>=end;
        if xs[i]==xs[last] {return xs[i];}
        return 0;
    }",
    );
    rejects(
        "fn f(s:[byte])->byte {
        var xs:[byte]=s;
        let end:size=len(xs);
        push(xs, 0);
        return xs[end+1];
    }",
        "missing effect 'panic'",
    );
}

#[test]
fn while_exit_only_proves_a_bound_without_a_break_from_that_loop() {
    accepts(
        "fn f(n:byte)->bool {
        var bits:[bool]=[];
        while len(bits)<256 {
            while true {break;}
            push(bits,false);
        }
        return bits[n];
    }",
    );
    rejects(
        "fn f(n:byte,stop:bool)->bool {
        var bits:[bool]=[];
        while len(bits)<256 {
            if stop {break;}
            push(bits,false);
        }
        return bits[n];
    }",
        "missing effect 'panic'",
    );
}

#[test]
fn offsets_and_constructed_fields_preserve_strict_boundaries() {
    accepts(
        "struct Chunk {end:size}
        fn f(s:bytes,start:$Index<s>,i:$Index<s>)->Chunk
            requires(i>=start) ensures(result.end>start) ensures(result.end<=len(s)) {
            return new Chunk {end:i+1};
        }
        fn trim(s:bytes,start:size,i:$Index<s>)->bytes {
            if i<=start {return \"\";}
            return slice(s,start,i-1);
        }",
    );
    rejects(
        "struct Chunk {end:size}
        fn f(s:bytes,i:$Index<s>)->Chunk ensures(result.end<len(s)) {
            return new Chunk {end:i+1};
        }",
        "missing effect 'panic'",
    );
    rejects(
        "fn f(s:bytes,start:size,i:$Index<s>)->bytes {
            if i<start || i==0 {return \"\";}
            return slice(s,start,i-1);
        }",
        "missing effect 'panic'",
    );
}
