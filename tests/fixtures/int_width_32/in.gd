# flags: --infer-types --int32
extends Node2D

var total := 0
var cells: Array[int] = [1]


func _ready():
	var big = 1 << 40
	total += get_child_count()
	z_index = total
	var v := Vector2i(total, 2) * total
	var child = get_child(total)
	print(big, maxi(total, 2), max(total, 1, 2), abs(total), v, child)
