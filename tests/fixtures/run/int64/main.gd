extends Node


func _ready():
	wide()
	get_tree().quit()


func wide():
	var big := 3000000000
	var step = 1 << 35
	var total: int = 0
	for i in range(big, big + 3):
		total += i
	var list: Array[int] = [big]
	p([big, step, total, list[0] * 2, maxi(big, 1), max(big, 2, 3), abs(-big), clampi(big, 0, big), wrapi(big, 0, 7), posmod(-big, 7), sign(big)])


func p(value):
	print("@@ ", value)
