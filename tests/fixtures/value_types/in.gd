extends Node2D

var cells: Array[Vector2] = [Vector2.ZERO]
var area := Rect2()


func _ready():
	position.x += 1.0
	$Sprite.position.y = 2
	area.position.x = 3.0
	cells[0].x += 1
	var local := Vector2()
	local.x = 4
	get_parent().get_parent().set_name("x")
