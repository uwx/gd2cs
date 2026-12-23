extends Node


func _ready():
	var d := {"a": 1}
	var arr := [1, 2, 3]
	for i in range(10, 0, -2):
		print(i)
	for i in range(0, 10, arr[0]):
		print(i)
	for key in d:
		print(key)
	for c in "ab":
		print(c)
	for v in arr:
		v += 1
		print(v)
	print(2 ** 8, 2.0 ** 2)
	print(1 in arr, "a" not in d)
	print("%s and %d" % ["x", 2])
	print(arr[-1])
	print("yes" if arr.size() > 2 else "no")
	var f := func(x: int): return x + 1
	print(f.call(1))
	var n := get_node_or_null("x") as Node2D
	print(n is Sprite2D, n is not Node, 1 and not 0 or false)
	print(max(1, 2, 3), min(1.5, 2), abs(-3), len(arr), clamp(5, 0, 1), int("4"), float(2), str(1, "a"))
