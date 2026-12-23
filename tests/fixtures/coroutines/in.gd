extends Node

signal done


func _ready():
	await get_tree().process_frame
	var x = await later(1)
	print(x)


func later(v: int) -> int:
	await done
	return v


func chain():
	await _ready()
