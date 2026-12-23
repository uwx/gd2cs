extends Node


func _ready():
	text("")
	text("abc")
	text("a,b,,c")
	text(",a,")
	text("x::y::z::")
	text("é😀,😀z")
	numbers()
	geometry()
	containers()
	bytes()
	get_tree().quit()


func text(s: String):
	for splitter in ["", ",", "::", "😀", "zz"]:
		p([s, splitter, s.get_slice_count(splitter)])
		for i in [-1, 0, 1, 2, 9]:
			p([i, s.get_slice(splitter, i)])
		for empty in [true, false]:
			for limit in [0, 1, 2]:
				p(s.rsplit(splitter, empty, limit))
	for code in [0, 44, 128512]:
		p([s.get_slicec(code, 0), s.get_slicec(code, 1), s.get_slicec(code, -1), s.remove_char(code), s.replace_char(code, 33)])
	for keys in ["", ",", "a😀", "zc:"]:
		p([s.remove_chars(keys), s.replace_chars(keys, 95)])
	p(s.to_wchar_buffer())
	p(s.to_wchar_buffer().get_string_from_wchar())
	p(s.to_utf8_buffer().get_string_from_utf8())
	p(s.to_utf8_buffer().hex_encode())

func numbers():
	for n in [0, 1, 255, -1, 1234567890123]:
		p([String.num_uint64(n), String.num_uint64(n, 16), String.num_uint64(n, 16, true), String.num_uint64(n, 2)])
	p(Color.hex64(-1))
	p(Color.hex64(0x123456789abcdef0))


func geometry():
	var rects = [Rect2i(0, 0, 4, 4), Rect2i(4, 0, 2, 2), Rect2i(1, 1, 1, 1), Rect2i(-3, -3, 2, 9), Rect2i(2, 2, 0, 0), Rect2i()]
	for a: Rect2i in rects:
		p([a.get_center(), a.has_area(), a.abs(), a.grow(2), a.grow(-3), a.grow_individual(1, 2, 3, 4)])
		for side in [0, 1, 2, 3]:
			p(a.grow_side(side, 2))
		for point in [Vector2i(0, 0), Vector2i(4, 4), Vector2i(3, 3), Vector2i(-2, 7)]:
			p([a.has_point(point), a.expand(point)])
		for b: Rect2i in rects.slice(0, 4):
			p([a.intersects(b), a.encloses(b), a.intersection(b), a.merge(b)])
	var bases = [Basis(), Basis(Vector3(2, 0, 0), Vector3(0, 2, 0), Vector3(0, 0, 2)), Basis(Vector3(1, 1, 0), Vector3(0, 1, 0), Vector3(0, 0, 1)), Basis(Vector3(0, 1, 0), 0.7)]
	for b: Basis in bases:
		p([b.is_conformal(), b.is_orthonormal()])
	var transforms = [Transform2D(), Transform2D(0.5, Vector2(1, 2)), Transform2D(Vector2(1, 0), Vector2(0, -1), Vector2()), Transform2D(Vector2(2, 0), Vector2(1, 1), Vector2(3, 3)), Transform2D(1.0, Vector2(2, 3), 0.0, Vector2(4, 5))]
	for t: Transform2D in transforms:
		p(t.is_conformal())
		for target in [Vector2(), Vector2(5, 1), Vector2(-2, -7)]:
			p(t.looking_at(target))
	var box := AABB(Vector3(0, 0, 0), Vector3(2, 2, 2))
	p(box.get_volume())
	for from in [Vector3(-1, 1, 1), Vector3(1, 1, 1), Vector3(3, 3, 3), Vector3(0, 1, 1), Vector3(1, -4, 1)]:
		for dir in [Vector3(1, 0, 0), Vector3(-1, -1, -1), Vector3(0, 1, 0), Vector3(), Vector3(1, 0.5, 0.25)]:
			p(box.intersects_ray(from, dir))


func containers():
	var a := [1, 3, 3, 5, 7]
	var alias = a
	for from in [-7, -2, 0, 2, 9]:
		p([a.find_custom(func(x): return x == 3, from), a.rfind_custom(func(x): return x == 3, from)])
	p([[].find_custom(func(x): return true), [].rfind_custom(func(x): return true)])
	for value in [0, 3, 4, 7, 9]:
		p([alias.bsearch_custom(value, func(x, y): return x < y), alias.bsearch_custom(value, func(x, y): return x < y, false)])
	var d := {"c": 3, "a": 1, "b": 1}
	var same = d
	d.sort()
	p([same.keys(), same.values()])
	var mixed := {2: "b", 1.5: "a", 10: "c"}
	mixed.sort()
	p(mixed.keys())
	p([d.find_key(1), d.find_key(3), d.find_key(9), d.find_key(1.0)])
	p([d.get_or_add("a", 7), d.get_or_add("z", 7), d.get_or_add("y"), same.size()])
	p([d.merged({"a": 5, "n": 6}), d.merged({"a": 5}, true), d.size()])
	p([d.recursive_equal(same, 0), d.recursive_equal({}, 0)])


func bytes():
	var b := PackedByteArray([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17])
	b.bswap16()
	p(b.hex_encode())
	b.bswap32(1, 2)
	p(b.hex_encode())
	b.bswap64(1)
	p(b.hex_encode())
	b.bswap16(0, 0)
	p(b.hex_encode())
	for mode in [0, 1, 2, 3]:
		var packed := b.compress(mode)
		p([mode, packed, packed.decompress(b.size(), mode)])
	p(b.compress(3).decompress_dynamic(100, 3))
	var room := PackedByteArray()
	room.resize(16)
	p([room.encode_var(2, "hi"), room.encode_var(12, "too long for this"), room.hex_encode()])
	p([room.decode_var(2), room.decode_var(2, false)])
	p(PackedStringArray(["a", "", "é"]).to_byte_array())
	p(PackedByteArray([65, 66]).get_string_from_ascii() + PackedByteArray([65, 0, 66, 0]).get_string_from_utf16() + PackedByteArray([67, 0, 0, 0]).get_string_from_utf32())
	var v2 := PackedVector2Array([Vector2(1, 1), Vector2(1, 2), Vector2(2, 0)])
	var v3 := PackedVector3Array([Vector3(1, 1, 1), Vector3(1, 1, 2)])
	var colors := PackedColorArray([Color(0, 0, 0), Color(0, 1, 0), Color(1, 0, 0)])
	p([v2.bsearch(Vector2(1, 2)), v2.bsearch(Vector2(1, 2), false), v2.bsearch(Vector2(9, 9)), v3.bsearch(Vector3(1, 1, 2)), colors.bsearch(Color(0, 1, 0)), colors.bsearch(Color(0, 1, 0), false)])
	p([^"a/b:c".hash(), ^"".hash()])


func p(value):
	print("@@ ", value)
