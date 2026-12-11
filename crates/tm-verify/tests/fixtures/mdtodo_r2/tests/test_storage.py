from mdtodo import storage


def test_load_empty():
    assert storage.load_todos() == []
